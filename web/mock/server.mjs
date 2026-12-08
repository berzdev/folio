#!/usr/bin/env node
// folio mock daemon: implements docs/api.md in memory so the web UI can be developed
// without a scanner. Zero dependencies. Run: `npm run mock` (port 8470, override with PORT).
//
// Simulation:
//   - live stream: multipart/x-mixed-replace of small generated PNG frames (browsers render
//     these in <img> exactly like MJPEG; the real daemon sends JPEG)
//   - capture -> `trigger`, then 1 page (2 for "spread") in `processing`, `ready` after ~1 s
//   - every 7th processed page fails, so the error state can be seen
//   - every 7th shot (offset from the failures) is flagged "blurry" with a `warning` event
//   - auto-capture: a fake page-turn cycle drives `motion` events and fires `auto` triggers
//   - export: a job that ticks to 100 % over ~3 s
//   - device: toggle "unplugged" with  curl -X POST localhost:8470/mock/unplug  (and /mock/plug)
//             fake a pedal press with  curl -X POST localhost:8470/mock/pedal

import http from 'node:http';
import zlib from 'node:zlib';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const PORT = Number(process.env.PORT ?? 8470);
const DIST = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../dist');

// ---------------------------------------------------------------- state

const rid = () => Math.random().toString(36).slice(2, 10);
const now = () => new Date().toISOString();

const defaultProfile = { color: 'color', layout: 'single', crop: true, deskew: true, flatfield: true };

const state = {
  connected: true,
  calibrated: false,
  active: null,
  settings: { auto_capture: false, auto_sensitivity: 0.5, settle_ms: 250, default_profile: { ...defaultProfile } },
  projects: new Map(), // id -> project (with pages)
  exports: new Map(),
  pageCounter: 0,
  shotCounter: 0,
};

function status() {
  return {
    version: '0.1.0-mock',
    device: state.connected
      ? { connected: true, model: 'CZUR Shine Ultra Pro', model_id: '0x2bdf:0x0283', firmware: 'mock-1.0', width: 4608, height: 3456, fps: 7.2 }
      : { connected: false, model: null, model_id: null, firmware: null, width: 0, height: 0, fps: 0 },
    worker: { available: true, ocr: true, ocr_languages: ['deu', 'eng', 'fra', 'frk'] },
    active_project: state.active,
    calibrated: state.calibrated,
    settings: state.settings,
    storage: { path: '/tmp/folio-mock', free_bytes: 50e9, volatile: false },
  };
}

function summary(p) {
  const first = p.pages[0];
  return {
    id: p.id, name: p.name, created: p.created, updated: p.updated, profile: p.profile,
    page_count: p.pages.length, cover: first?.thumb ? `${first.thumb}?v=${first.rev}` : null,
  };
}

function touch(p) {
  p.updated = now();
  broadcast('project', summary(p));
}

// ---------------------------------------------------------------- SSE

const clients = new Set();
function broadcast(event, data) {
  const msg = `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;
  for (const res of clients) res.write(msg);
}

setInterval(() => { for (const res of clients) res.write(': ping\n\n'); }, 15000);

// ---------------------------------------------------------------- images

// Minimal PNG encoder (RGB, filter 0) using node:zlib.
const crcTable = new Int32Array(256).map((_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c;
});
function crc32(buf) {
  let c = -1;
  for (let i = 0; i < buf.length; i++) c = crcTable[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
}
function chunk(type, data) {
  const len = Buffer.alloc(4); len.writeUInt32BE(data.length);
  const td = Buffer.concat([Buffer.from(type), data]);
  const crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(td));
  return Buffer.concat([len, td, crc]);
}
function png(w, h, px) {
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) {
    raw[y * (w * 3 + 1)] = 0;
    px.copy(raw, y * (w * 3 + 1) + 1, y * w * 3, (y + 1) * w * 3);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8; ihdr[9] = 2; ihdr[10] = 0; ihdr[11] = 0; ihdr[12] = 0;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr), chunk('IDAT', zlib.deflateSync(raw, { level: 1 })), chunk('IEND', Buffer.alloc(0)),
  ]);
}

// Live frame: dark mat with a "book" whose page shifts while turning.
const FW = 480, FH = 360;
let turn = 0; // 0..1 page turn animation
function frame(t) {
  const px = Buffer.alloc(FW * FH * 3);
  const off = Math.sin(turn * Math.PI) * 60;
  for (let y = 0; y < FH; y++) {
    for (let x = 0; x < FW; x++) {
      const i = (y * FW + x) * 3;
      let r = 28, g = 30, b = 36; // mat
      const inBook = x > 70 && x < 410 && y > 50 && y < 320;
      if (inBook) {
        const shade = 235 - Math.abs(x - 240) * 0.12;
        r = g = b = shade;
        if (Math.abs(x - 240) < 2) r = g = b = 170; // gutter
        // text lines
        const lx = x < 240 ? x - 90 : x - 260;
        if (y > 80 && y < 300 && (y % 14) < 3 && lx > 0 && lx < 130 - ((y * 7) % 40)) r = g = b = 90;
        // turning page
        if (turn > 0 && x > 240 - off && x < 410 - off * 1.4 && x > 240 - off * 2) { r = 250; g = 250; b = 247; }
      }
      // moving scan line so you can see the stream is live
      if (Math.abs(y - ((t / 20) % FH)) < 1) { r = 245; g = 181; b = 68; }
      px[i] = r; px[i + 1] = g; px[i + 2] = b;
    }
  }
  return png(FW, FH, px);
}

// Placeholder page images as SVG (served with image/svg+xml whatever the extension).
const tints = { color: ['#fffaf0', '#c0392b'], gray: ['#f4f4f4', '#555'], bw: ['#ffffff', '#000'], original: ['#efe6d2', '#7a5c2e'] };
function pageSvg(page, n, w, h, raw) {
  const [bg, ink] = tints[page.profile?.color ?? page._color ?? 'color'] ?? tints.color;
  const lines = Array.from({ length: 22 }, (_, i) =>
    `<rect x="${w * 0.12}" y="${h * 0.2 + i * h * 0.03}" width="${w * (0.5 + ((i * 37) % 30) / 100)}" height="${h * 0.008}" fill="${ink}" opacity="0.55"/>`).join('');
  if (raw) {
    return `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">
<rect width="100%" height="100%" fill="#1c1e24"/>
<g transform="rotate(-2 ${w / 2} ${h / 2})"><rect x="${w * 0.1}" y="${h * 0.08}" width="${w * 0.8}" height="${h * 0.84}" fill="#e9e4d8"/>
<text x="${w / 2}" y="${h / 2}" font-family="sans-serif" font-size="${h * 0.12}" text-anchor="middle" fill="#888">RAW ${n}</text></g></svg>`;
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">
<rect width="100%" height="100%" fill="${bg}"/>
<rect x="${w * 0.12}" y="${h * 0.08}" width="${w * 0.5}" height="${h * 0.04}" fill="${ink}"/>
${lines}
<text x="${w / 2}" y="${h * 0.93}" font-family="serif" font-size="${h * 0.035}" text-anchor="middle" fill="${ink}">— ${n} —</text>
<g transform="rotate(${page.rotation} ${w / 2} ${h / 2})"><text x="${w / 2}" y="${h * 0.6}" font-family="sans-serif" font-weight="700" font-size="${h * 0.16}" text-anchor="middle" fill="${ink}" opacity="0.12">${n}</text></g>
</svg>`;
}

// ---------------------------------------------------------------- pages

function makePage(p, shot, side) {
  const id = rid();
  return {
    id, shot, side, created: now(), state: 'processing', error: null, rotation: 0, corners: null, profile: null,
    sharpness: null, blur: null, warnings: [],
    width: 0, height: 0,
    raw: `/files/${p.id}/raw/${shot}.jpg`, image: null, thumb: null, rev: 0,
    _n: ++state.pageCounter,
  };
}

function runProcessing(p, page) {
  page.state = 'processing';
  page.rev++;
  broadcast('page_updated', { project: p.id, page: pub(page) });
  setTimeout(() => {
    if (!p.pages.includes(page)) return;
    if (page._n % 7 === 0 && page.rev === 1) {
      page.state = 'error';
      page.error = 'mock: page edge not found';
    } else {
      const color = (page.profile ?? p.profile).color;
      page.state = 'ready';
      page.error = null;
      page.width = page.rotation % 180 ? 3508 : 2480;
      page.height = page.rotation % 180 ? 2480 : 3508;
      page.image = `/files/${p.id}/pages/${page.id}.${color === 'bw' ? 'png' : 'jpg'}`;
      page.thumb = `/files/${p.id}/thumbs/${page.id}.jpg`;
      page.sharpness = page._blurry ? 400 : 5000 + Math.round(Math.random() * 1500);
    }
    // like the daemon: detected_corners only in this post-processing event (and GET project)
    const v = pub(page);
    if (page.state === 'ready' && !page.corners) v.detected_corners = detected;
    broadcast('page_updated', { project: p.id, page: v });
    // one warning per shot, on its first page
    if (page._blurry && page.rev === 1 && page.state === 'ready' && !page.warnings.includes('blurry')) {
      page.warnings.push('blurry');
      broadcast('page_updated', { project: p.id, page: pub(page) });
      if (p.pages.find((x) => x.shot === page.shot) === page) {
        broadcast('warning', { project: p.id, page: page.id, index: p.pages.indexOf(page), kind: 'blurry' });
      }
    }
    if (page._looksSingle && page.rev === 1 && page.state === 'ready' && !page.warnings.includes('layout')) {
      for (const x of p.pages.filter((x) => x.shot === page.shot)) {
        if (!x.warnings.includes('layout')) x.warnings.push('layout');
        broadcast('page_updated', { project: p.id, page: pub(x) });
      }
      if (p.pages.find((x) => x.shot === page.shot) === page) {
        broadcast('warning', { project: p.id, page: page.id, index: p.pages.indexOf(page), kind: 'layout', hint: 'single' });
      }
    }
    if (p.pages[0] === page) touch(p);
  }, 900 + Math.random() * 500);
}

const detected = [[0.1, 0.08], [0.9, 0.09], [0.89, 0.92], [0.11, 0.91]];
const pub = (page) => Object.fromEntries(Object.entries(page).filter(([k]) => !k.startsWith('_')));
const pubProject = (p) => ({
  ...p,
  pages: p.pages.map((pg) => ({ ...pub(pg), detected_corners: pg.state === 'ready' ? detected : null })),
});

function capture(p, source, opts = {}) {
  const shot = rid();
  const blurry = ++state.shotCounter % 7 === 3;
  // every 11th book shot "looks like a single page" (layout warning, like the worker's layout_hint)
  const looksSingle = state.shotCounter % 11 === 0;
  broadcast('trigger', { source, project: p.id, replace: opts.replace ?? null });
  setTimeout(() => {
    const spread = p.profile.layout === 'spread';
    const sides = spread ? ['left', 'right'] : [null];
    let at = p.pages.length;
    if (opts.replace) {
      const old = p.pages.find((x) => x.id === opts.replace);
      if (old) {
        const victims = p.pages.filter((x) => x.id === old.id || (old.side && x.shot === old.shot));
        at = p.pages.indexOf(victims[0]);
        for (const v of victims) {
          p.pages.splice(p.pages.indexOf(v), 1);
          broadcast('page_deleted', { project: p.id, page: v.id });
        }
      }
    } else if (opts.after) {
      const i = p.pages.findIndex((x) => x.id === opts.after);
      if (i >= 0) at = i + 1;
    }
    for (const side of sides) {
      const page = makePage(p, shot, side);
      page._blurry = blurry;
      page._looksSingle = looksSingle && spread;
      p.pages.splice(at, 0, page);
      broadcast('page', { project: p.id, page: pub(page), index: at });
      at++;
      runProcessing(p, page);
    }
    touch(p);
  }, state.settings.settle_ms);
  return shot;
}

// ---------------------------------------------------------------- auto-capture simulation

let autoPhase = 0;
setInterval(() => {
  if (!state.settings.auto_capture || !state.connected) {
    turn = 0;
    return;
  }
  // 6 s cycle: 0-1.5 s turning (high motion), then settling, trigger once still.
  autoPhase = (autoPhase + 0.25) % 6;
  let level;
  if (autoPhase < 1.5) { turn = autoPhase / 1.5; level = 0.6 + Math.random() * 0.4; }
  else { turn = 0; level = Math.max(0, 1 - (autoPhase - 1.5) / 1.5) * (0.6 + Math.random() * 0.2); }
  const stable = level < 0.05;
  broadcast('motion', { level: Math.round(level * 100) / 100, stable });
  if (autoPhase === 3.25) {
    const p = state.projects.get(state.active);
    if (p) capture(p, 'auto');
  }
}, 250);

// ---------------------------------------------------------------- HTTP

function send(res, code, body, headers = {}) {
  if (body === undefined) { res.writeHead(code, headers); return res.end(); }
  const data = typeof body === 'string' || Buffer.isBuffer(body) ? body : JSON.stringify(body);
  res.writeHead(code, { 'Content-Type': typeof body === 'object' && !Buffer.isBuffer(body) ? 'application/json' : 'text/plain', ...headers });
  res.end(data);
}
const err = (res, code, msg) => send(res, code, { error: msg });

async function readJson(req) {
  let s = '';
  for await (const c of req) s += c;
  if (!s) return {};
  return JSON.parse(s);
}

const mime = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png', '.json': 'application/json', '.ico': 'image/x-icon' };

function serveStatic(req, res, url) {
  if (!fs.existsSync(DIST)) {
    return send(res, 200, 'folio mock API is running. Start the UI with `npm run dev` (http://localhost:5173), or `npm run build` to serve it from here.');
  }
  let f = path.join(DIST, path.normalize(decodeURIComponent(url.pathname)).replace(/^(\.\.[/\\])+/, ''));
  if (!f.startsWith(DIST) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) f = path.join(DIST, 'index.html');
  res.writeHead(200, { 'Content-Type': mime[path.extname(f)] ?? 'application/octet-stream' });
  fs.createReadStream(f).pipe(res);
}

function stream(req, res) {
  if (!state.connected) return err(res, 503, 'no device');
  const B = 'foliomockframe';
  res.writeHead(200, { 'Content-Type': `multipart/x-mixed-replace; boundary=${B}`, 'Cache-Control': 'no-store', Connection: 'close' });
  const tick = () => {
    if (!state.connected) { res.end(); return; }
    const img = frame(Date.now());
    res.write(`--${B}\r\nContent-Type: image/png\r\nContent-Length: ${img.length}\r\n\r\n`);
    res.write(img);
    res.write('\r\n');
  };
  tick();
  const iv = setInterval(tick, 1000 / 7);
  req.on('close', () => clearInterval(iv));
}

const routes = [];
const route = (method, pattern, fn) => routes.push({ method, re: new RegExp(`^${pattern.replace(/:(\w+)/g, '(?<$1>[^/]+)')}$`), fn });

route('GET', '/api/status', (q, r) => send(r, 200, status()));

route('GET', '/api/events', (req, res) => {
  res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache', Connection: 'keep-alive' });
  res.write(`retry: 2000\nevent: status\ndata: ${JSON.stringify(status())}\n\n`);
  clients.add(res);
  req.on('close', () => clients.delete(res));
});

route('GET', '/api/stream.mjpg', stream);
for (const p of ['/api/preview.jpg', '/api/snapshot.jpg']) {
  route('GET', p, (q, r) => (state.connected ? send(r, 200, frame(Date.now()), { 'Content-Type': 'image/png' }) : err(r, 503, 'no device')));
}

route('GET', '/api/projects', (q, r) =>
  send(r, 200, [...state.projects.values()].sort((a, b) => b.created.localeCompare(a.created)).map(summary)));

route('POST', '/api/projects', async (req, res) => {
  const b = await readJson(req);
  const name = typeof b.name === 'string' && b.name.trim() ? b.name.trim() : 'Untitled';
  const p = { id: rid(), name, created: now(), updated: now(), profile: { ...(b.profile ?? state.settings.default_profile) }, pages: [] };
  state.projects.set(p.id, p);
  state.active = p.id;
  broadcast('project', summary(p));
  broadcast('status', status());
  send(res, 201, pubProject(p));
});

const getP = (res, id) => state.projects.get(id) ?? (err(res, 404, 'project not found'), null);

route('GET', '/api/projects/:id', (req, res, m) => {
  const p = getP(res, m.id);
  if (p) send(res, 200, pubProject(p));
});

route('PATCH', '/api/projects/:id', async (req, res, m) => {
  const p = getP(res, m.id);
  if (!p) return;
  const b = await readJson(req);
  if (b.order) {
    const ids = new Set(p.pages.map((x) => x.id));
    if (b.order.length !== ids.size || !b.order.every((id) => ids.delete(id))) return err(res, 400, 'order must contain every page id exactly once');
    const byId = new Map(p.pages.map((x) => [x.id, x]));
    p.pages = b.order.map((id) => byId.get(id));
  }
  if (b.name) p.name = b.name;
  if (b.profile) {
    const next = { ...p.profile, ...b.profile };
    // layout only affects new captures; other changes reprocess pages without their own profile
    const changed = JSON.stringify({ ...next, layout: p.profile.layout }) !== JSON.stringify(p.profile);
    p.profile = next;
    if (changed) for (const page of p.pages) if (!page.profile) runProcessing(p, page);
  }
  touch(p);
  send(res, 200, pubProject(p));
});

route('DELETE', '/api/projects/:id', (req, res, m) => {
  if (!getP(res, m.id)) return;
  state.projects.delete(m.id);
  broadcast('project_deleted', { id: m.id });
  if (state.active === m.id) { state.active = null; broadcast('status', status()); }
  send(res, 204);
});

route('PUT', '/api/active', async (req, res) => {
  const b = await readJson(req);
  if (b.project !== null && !state.projects.has(b.project)) return err(res, 404, 'project not found');
  state.active = b.project;
  broadcast('status', status());
  send(res, 200, status());
});

route('POST', '/api/projects/:id/capture', async (req, res, m) => {
  const p = getP(res, m.id);
  if (!p) return;
  if (!state.connected) return err(res, 503, 'scanner not connected');
  const b = await readJson(req);
  if (b.replace && !p.pages.some((x) => x.id === b.replace)) return err(res, 404, 'page to replace not found');
  const source = b.source === 'key' ? 'key' : b.source === 'ui' || b.source === undefined ? 'ui' : 'api';
  send(res, 202, { shot: capture(p, source, b) });
});

const getPage = (res, p, id) => p.pages.find((x) => x.id === id) ?? (err(res, 404, 'page not found'), null);

route('PATCH', '/api/projects/:id/pages/:page', async (req, res, m) => {
  const p = getP(res, m.id); if (!p) return;
  const page = getPage(res, p, m.page); if (!page) return;
  const b = await readJson(req);
  if (b.rotation !== undefined) {
    if (![0, 90, 180, 270].includes(b.rotation)) return err(res, 400, 'rotation must be 0/90/180/270');
    page.rotation = b.rotation;
  }
  if (b.corners !== undefined) page.corners = b.corners;
  if (b.profile !== undefined) page.profile = b.profile;
  runProcessing(p, page);
  send(res, 200, pub(page));
});

route('DELETE', '/api/projects/:id/pages/:page', (req, res, m) => {
  const p = getP(res, m.id); if (!p) return;
  const page = getPage(res, p, m.page); if (!page) return;
  p.pages.splice(p.pages.indexOf(page), 1);
  broadcast('page_deleted', { project: p.id, page: page.id });
  touch(p);
  send(res, 204);
});

route('POST', '/api/projects/:id/pages/:page/reprocess', (req, res, m) => {
  const p = getP(res, m.id); if (!p) return;
  const page = getPage(res, p, m.page); if (!page) return;
  runProcessing(p, page);
  send(res, 200, pub(page));
});

route('POST', '/api/projects/:id/pages/:page/layout', async (req, res, m) => {
  const p = getP(res, m.id); if (!p) return;
  const page = getPage(res, p, m.page); if (!page) return;
  const b = await readJson(req);
  if (b.layout !== 'single' && b.layout !== 'spread') return err(res, 400, 'layout must be single or spread');
  // replace the shot's pages in place, like the daemon
  const index = p.pages.findIndex((x) => x.shot === page.shot);
  for (const old of p.pages.filter((x) => x.shot === page.shot)) {
    p.pages.splice(p.pages.indexOf(old), 1);
    broadcast('page_deleted', { project: p.id, page: old.id });
  }
  const sides = b.layout === 'single' ? [null] : ['left', 'right'];
  const pages = sides.map((s) => makePage(p, page.shot, s));
  pages.forEach((pg, k) => {
    p.pages.splice(index + k, 0, pg);
    broadcast('page', { project: p.id, page: pub(pg), index: index + k });
    runProcessing(p, pg);
  });
  touch(p);
  send(res, 200, { pages: pages.map(pub) });
});

route('POST', '/api/projects/:id/export', async (req, res, m) => {
  const p = getP(res, m.id); if (!p) return;
  const b = await readJson(req);
  if (b.format !== 'pdf' && b.format !== 'zip') return err(res, 400, 'format must be pdf or zip');
  if (!p.pages.length) return err(res, 400, 'project has no pages');
  const job = { job: rid(), project: p.id, state: 'running', progress: 0, download: null, error: null, _req: b, _name: p.name };
  state.exports.set(job.job, job);
  const iv = setInterval(() => {
    job.progress = Math.min(1, Math.round((job.progress + 0.1) * 100) / 100);
    if (job.progress >= 1) {
      clearInterval(iv);
      job.state = 'done';
      job.download = `/api/exports/${job.job}/download`;
    }
    broadcast('export', pub(job));
  }, 300);
  broadcast('export', pub(job));
  send(res, 202, { job: job.job });
});

route('GET', '/api/exports/:job', (req, res, m) => {
  const j = state.exports.get(m.job);
  j ? send(res, 200, pub(j)) : err(res, 404, 'job not found');
});

route('GET', '/api/exports/:job/download', (req, res, m) => {
  const j = state.exports.get(m.job);
  if (!j || j.state !== 'done') return err(res, 404, 'not ready');
  const safe = j._name.replace(/[^\w.-]+/g, '_');
  if (j._req.format === 'pdf') {
    const pdf = '%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj 2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj 3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n';
    return send(res, 200, pdf, { 'Content-Type': 'application/pdf', 'Content-Disposition': `attachment; filename="${safe}.pdf"` });
  }
  // empty but valid zip (end-of-central-directory record only)
  const zip = Buffer.from([0x50, 0x4b, 0x05, 0x06, ...new Array(18).fill(0)]);
  send(res, 200, zip, { 'Content-Type': 'application/zip', 'Content-Disposition': `attachment; filename="${safe}.zip"` });
});

route('POST', '/api/device/focus', (req, res) => {
  if (!state.connected) return err(res, 503, 'scanner not connected');
  setTimeout(() => send(res, 200, { position: 30 + Math.floor(Math.random() * 20) }), 1200);
});
route('POST', '/api/device/calibrate', (req, res) => {
  if (!state.connected) return err(res, 503, 'scanner not connected');
  setTimeout(() => { state.calibrated = true; broadcast('status', status()); send(res, 200, status()); }, 1500);
});
route('DELETE', '/api/device/calibrate', (req, res) => {
  state.calibrated = false; broadcast('status', status()); send(res, 200, status());
});

route('GET', '/api/settings', (q, r) => send(r, 200, state.settings));
route('PUT', '/api/settings', async (req, res) => {
  const b = await readJson(req);
  const s = state.settings;
  if (typeof b.auto_capture === 'boolean') s.auto_capture = b.auto_capture;
  if (typeof b.auto_sensitivity === 'number') s.auto_sensitivity = Math.max(0, Math.min(1, b.auto_sensitivity));
  if (Number.isInteger(b.settle_ms)) s.settle_ms = Math.max(0, b.settle_ms);
  if (b.default_profile) s.default_profile = { ...s.default_profile, ...b.default_profile };
  broadcast('status', status());
  send(res, 200, s);
});

// files: /files/<project>/<raw|pages|thumbs>/<file>
route('GET', '/files/:project/:kind/:file', (req, res, m) => {
  const p = state.projects.get(m.project);
  if (!p) return err(res, 404, 'not found');
  const stem = m.file.replace(/\.[^.]+$/, '');
  const page = m.kind === 'raw' ? p.pages.find((x) => x.shot === stem) : p.pages.find((x) => x.id === stem);
  if (!page) return err(res, 404, 'not found');
  const n = p.pages.indexOf(page) + 1;
  const svg =
    m.kind === 'raw' ? pageSvg(page, n, 1600, 1200, true)
    : m.kind === 'thumbs' ? pageSvg({ ...page, _color: p.profile.color }, n, 283, 400)
    : pageSvg({ ...page, _color: p.profile.color }, n, page.width || 2480, page.height || 3508);
  send(res, 200, svg, { 'Content-Type': 'image/svg+xml', 'Cache-Control': 'max-age=3600' });
});

// mock controls
route('POST', '/mock/unplug', (q, r) => { state.connected = false; broadcast('status', status()); send(r, 200, 'unplugged\n'); });
route('POST', '/mock/plug', (q, r) => { state.connected = true; broadcast('status', status()); send(r, 200, 'plugged\n'); });
route('POST', '/mock/pedal', (q, r) => {
  const p = state.projects.get(state.active);
  if (!p) return err(r, 409, 'no active project');
  capture(p, 'pedal');
  send(r, 200, 'click\n');
});

http.createServer(async (req, res) => {
  const url = new URL(req.url ?? '/', 'http://x');
  try {
    for (const r of routes) {
      if (r.method !== req.method) continue;
      const m = r.re.exec(url.pathname);
      if (m) return await r.fn(req, res, m.groups ?? {});
    }
    if (url.pathname.startsWith('/api/') || url.pathname.startsWith('/files/')) return err(res, 404, 'not found');
    if (req.method === 'GET') return serveStatic(req, res, url);
    err(res, 405, 'method not allowed');
  } catch (e) {
    console.error(e);
    if (!res.headersSent) err(res, 400, String(e?.message ?? e));
  }
}).listen(PORT, () => {
  console.log(`folio mock on http://localhost:${PORT}  (UI dev server: npm run dev -> http://localhost:5173)`);
  console.log('  controls: curl -X POST localhost:%d/mock/{pedal,unplug,plug}', PORT);
});
