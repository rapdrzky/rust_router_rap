#!/usr/bin/env node
// Dev orchestrator for Rap Router.
//
// One command runs the whole stack in developer mode:
//   1. build both web apps (dashboard, then landing) into out/static, which the
//      Rust gateway serves
//   2. build + run the Rust gateway with API + static pages on a single port
//   3. watch web/*/src + web/shared-public -> rebuild, then tell open browser
//      tabs to reload (via an injected SSE client in the built HTML)
//   4. watch crates/ (+ Cargo.toml) -> rebuild and restart the gateway
//
// No external watch libraries: Node's recursive fs.watch on Linux is used with
// a small debounce. Ctrl-C stops the gateway and the watchers cleanly.

import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';

const ROOT = path.resolve(import.meta.dirname, '..');
const VITE = path.join(ROOT, 'node_modules', 'vite', 'bin', 'vite.js');
// Dashboard must build first: it empties out/static, and the landing build
// only adds its own file to that directory.
const WEB_APPS = [path.join(ROOT, 'web', 'dashboard'), path.join(ROOT, 'web', 'landing')];
const BACKEND = ROOT;
const STATIC = path.join(ROOT, 'out', 'static');
const RUNTIME_DEV = path.join(ROOT, 'runtime', 'dev');

// Load .env (KEY=VALUE, # comments) into the dev environment so the gateway
// sees RR_DASHBOARD_PASSWORD / RR_TUNNEL_TOKEN_* like it would in production.
function loadEnvFile(file) {
  if (!fs.existsSync(file)) return;
  for (const raw of fs.readFileSync(file, 'utf8').split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;
    const eq = line.indexOf('=');
    if (eq <= 0) continue;
    const key = line.slice(0, eq).trim();
    const value = line.slice(eq + 1).trim().replace(/^(['"])(.*)\1$/, '$2');
    // .env is authoritative for dev: the omp service wrapper can inherit a
    // stale copy from an earlier run, so always overwrite what .env defines.
    process.env[key] = value;
  }
}
loadEnvFile(path.join(ROOT, '.env'));
function args(argv) {
  const out = { host: '127.0.0.1', port: '20128', upstream: null };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--host' && argv[i + 1]) out.host = argv[++i];
    else if (argv[i] === '--port' && argv[i + 1]) out.port = argv[++i];
    else if (argv[i] === '--upstream' && argv[i + 1]) out.upstream = argv[++i];
    else if (argv[i] === '--help' || argv[i] === '-h') {
      console.log('usage: node scripts/dev.mjs [--host 127.0.0.1] [--port 20128] [--upstream PORT]');
      process.exit(0);
    }
  }
  return out;
}

const opts = args(process.argv.slice(2));
const PORT = Number(opts.port);
const UPSTREAM = Number(opts.upstream || PORT);
const SSE_PORT = UPSTREAM + 1;
const logDir = RUNTIME_DEV;
fs.mkdirSync(logDir, { recursive: true });

const now = () => new Date().toLocaleTimeString('en-GB', { hour12: false });
const log = (...parts) => console.log(`[${now()}]`, ...parts);

// --- live-reload SSE hub ---------------------------------------------------
// Browsers subscribe to /__raprouter_reload. After each successful frontend
// rebuild the hub broadcasts an event; injected clients call location.reload().
const RELOAD_PATH = '/__raprouter_reload';
const clients = new Set();

function broadcastReload(label) {
  for (const res of clients) {
    try {
      res.write(`data: ${JSON.stringify({ file: label })}\n\n`);
    } catch {
      clients.delete(res);
    }
  }
  if (clients.size) log(`reload → ${clients.size} browser(s) · ${label}`);
}

const reloadServer = http.createServer((req, res) => {
  if (req.url?.split('?')[0] !== RELOAD_PATH) {
    res.writeHead(404).end('not found');
    return;
  }
  res.writeHead(200, {
    'Content-Type': 'text/event-stream',
    'Cache-Control': 'no-cache, no-transform',
    Connection: 'keep-alive',
    'Access-Control-Allow-Origin': '*',
  });
  res.write(': connected\n\n');
  clients.add(res);
  req.on('close', () => clients.delete(res));
});
reloadServer.listen(SSE_PORT, opts.host);

const RELOAD_CLIENT = `<script>(function(){var s=window.location.protocol+'//'+window.location.hostname+':${SSE_PORT}';var es=new EventSource(s+'${RELOAD_PATH}');es.onmessage=function(){location.reload()};})();</script>`;


// Inject the SSE client into every built HTML page so a rebuild reloads the
// browser. Replaces any stale injected tag from a previous run.
function injectReloadClient() {
  if (!fs.existsSync(STATIC)) return;
  for (const file of fs.readdirSync(STATIC)) {
    if (!file.endsWith('.html')) continue;
    const full = path.join(STATIC, file);
    const html = fs.readFileSync(full, 'utf8');
    const stripped = html.replace(/<script>\(function\(\)\{var (?:es|s)=new EventSource[^<]*<\/script>/g, '');
    const final = stripped.includes('__raprouter_reload')
      ? stripped
      : stripped.replace('</head>', `${RELOAD_CLIENT}</head>`);
    if (final !== html) fs.writeFileSync(full, final);
  }
}

// --- child process helpers -------------------------------------------------
function run(cmd, cmdArgs, options = {}) {
  return spawnSync(cmd, cmdArgs, {
    cwd: options.cwd || ROOT,
    env: { ...process.env, ...(options.env || {}) },
    stdio: options.quiet ? 'ignore' : 'inherit',
  });
}

let gateway = null;
let frontendBusy = false;
let backendBusy = false;
let frontendPending = false;
let backendPending = false;
let shuttingDown = false;

function buildFrontend(reason) {
  if (frontendBusy) {
    frontendPending = true;
    return;
  }
  frontendBusy = true;
  log(`frontend change → ${reason} · building`);
  const started = Date.now();
  try {
    for (const app of WEB_APPS) {
      const result = run('node', [VITE, 'build'], {
        cwd: app,
        env: { RAPROUTER_DEV_PORT: String(UPSTREAM) },
      });
      if (result.status !== 0) {
        log(`${path.basename(app)} build FAILED (see output above)`);
        return;
      }
    }
    injectReloadClient();
    log(`frontend built in ${((Date.now() - started) / 1000).toFixed(1)}s`);
    broadcastReload(reason);
  } finally {
    frontendBusy = false;
    if (frontendPending) {
      frontendPending = false;
      buildFrontend(reason);
    }
  }
}

function buildBackend(reason) {
  if (backendBusy) {
    backendPending = true;
    return;
  }
  backendBusy = true;
  log(`backend change → ${reason} · compiling`);
  const started = Date.now();
  try {
    const result = run('cargo', ['build'], { cwd: BACKEND });
    if (result.status !== 0) {
      log('backend build FAILED (backend unchanged, see output above)');
      return;
    }
    log(`backend compiled in ${((Date.now() - started) / 1000).toFixed(1)}s`);
    restartGateway();
  } finally {
    backendBusy = false;
    if (backendPending) {
      backendPending = false;
      buildBackend(reason);
    }
  }
}

function stopGateway() {
  if (!gateway) return;
  const child = gateway;
  gateway = null;
  if (child._cancelRetry) child._cancelRetry();
  if (child.exitCode === null) {
    child.kill('SIGTERM');
    const timer = setTimeout(() => child.kill('SIGKILL'), 3000);
    child.once('exit', () => clearTimeout(timer));
  }
}

function startGateway(attempt = 0) {
  const out = fs.openSync(path.join(logDir, 'gateway.log'), 'a');
  const child = spawn(path.join(ROOT, 'target', 'debug', 'raprouter'), [], {
    cwd: ROOT,
    env: {
      ...process.env,
      RAPROUTER_HOST: opts.host,
      RAPROUTER_PORT: String(UPSTREAM),
      RAPROUTER_DEV_MODE: '1',
      RAPROUTER_DEV_SSE_PORT: String(SSE_PORT),
    },
    stdio: ['ignore', out, out],
  });
  gateway = child;
  let retryTimer = null;
  child.once('exit', (code, signal) => {
    if (shuttingDown || gateway !== child) return;
    if (attempt < 10 && code !== 0) {
      retryTimer = setTimeout(() => startGateway(attempt + 1), 500);
      return;
    }
    clearTimeout(retryTimer);
    log(`gateway exited (${signal || code}) — restart after next backend build`);
  });
  child._cancelRetry = () => clearTimeout(retryTimer);
  if (attempt === 0) log(`gateway started (pid ${child.pid}) on ${opts.host}:${UPSTREAM}`);
}

function restartGateway() {
  log('restarting gateway');
  stopGateway();
  setTimeout(() => {
    if (!shuttingDown) startGateway();
  }, 500);
}

// --- watchers --------------------------------------------------------------
const WATCH_ROOTS = [
  path.join(ROOT, 'web', 'dashboard', 'src'),
  path.join(ROOT, 'web', 'landing', 'src'),
  path.join(ROOT, 'web', 'shared-public'),
  path.join(ROOT, 'crates'),
  path.join(ROOT, 'Cargo.toml'),
];

function watch(label, dir, onChange) {
  if (!fs.existsSync(dir)) return;
  let timer = null;
  fs.watch(dir, { recursive: true }, (_event, filename) => {
    const name = filename?.toString() || '';
    if (!name || name.includes('node_modules') || name.startsWith('.')) return;
    clearTimeout(timer);
    timer = setTimeout(() => onChange(`${label}/${name}`), 250);
  });
}

// --- main ------------------------------------------------------------------
function main() {
  log('preparing dev server');

  // Ensure static/index.html exists before paths::resolve() scans for the
  // root marker; a first-run build is mandatory.
  if (!fs.existsSync(path.join(STATIC, 'index.html'))) {
    for (const app of WEB_APPS) {
      const result = run('node', [VITE, 'build'], {
        cwd: app,
        env: { RAPROUTER_DEV_PORT: String(UPSTREAM) },
        quiet: true,
      });
      if (result.status !== 0) {
        console.error(`fatal: initial ${path.basename(app)} build failed`);
        process.exit(1);
      }
    }
  }
  injectReloadClient();

  const build = run('cargo', ['build'], { cwd: BACKEND });
  if (build.status !== 0) {
    console.error('fatal: backend build failed');
    process.exit(1);
  }

  startGateway();

  const frontendRoot = path.join(ROOT, 'web');
  for (const dir of WATCH_ROOTS) {
    const isFrontend = dir.startsWith(frontendRoot);
    watch(isFrontend ? 'frontend' : 'backend', dir, (file) => {
      if (shuttingDown) return;
      if (isFrontend) buildFrontend(file);
      else buildBackend(file);
    });
  }
  log(`dev server on http://${opts.host}:${PORT} (gateway upstream ${opts.host}:${UPSTREAM})`);
  log(`dashboard: http://${opts.host}:${PORT}/ringkasan`);
  log('watching web/*/src, web/shared-public, crates · ctrl-c to stop');
}

function shutdown() {
  if (shuttingDown) return;
  shuttingDown = true;
  stopGateway();
  for (const res of clients) res.end();
  clients.clear();
  reloadServer.close();
  log('dev server stopped');
  process.exit(0);
}

process.on('SIGINT', shutdown);
process.on('SIGTERM', shutdown);

main();
