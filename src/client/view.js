import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import WebSocket, { WebSocketServer } from 'ws';
import { color, heartbeat } from '../common.js';
import { agentHeaders, request } from './http.js';
import { openSession } from './session.js';

const VIEWER_HTML = path.join(path.dirname(fileURLToPath(import.meta.url)), 'viewer.html');
const ALLOWED = new Set([
  'GET /devices', 'GET /stream', 'GET /screen', 'GET /screenshot',
  'POST /input', 'POST /sim', 'GET /info',
]);

// Serves the simulator window on 127.0.0.1 and forwards its requests to the
// Mac with the pairing token, so the token never reaches the page itself.
export async function startViewer(cfg, { device, quality, port = 0, open = true }) {
  const key = crypto.randomBytes(18).toString('base64url');
  const pages = new Set(); // /api/events sockets, told when the Mac comes and goes
  const relays = new Set(); // live view relays
  const upstreams = new Set(); // proxied HTTP requests to the Mac

  let mac = { t: 'mac', state: 'connecting', msg: '' };
  const session = openSession(cfg, {
    reconnect: true,
    onState: (state, msg = '') => {
      mac = { t: 'mac', state, msg };
      if (state === 'online') console.log(`${color.green('✓')} Connected to the Mac`);
      else console.log(color.red(`✗ ${msg}${state === 'offline' ? ' Reconnecting…' : ''}`));
      if (state !== 'online') {
        // Cut everything that was going through the lost connection right away.
        for (const r of relays) r.drop(state === 'refused' ? 4003 : 4000, msg);
        for (const u of upstreams) u.destroy();
      }
      for (const p of pages) if (p.readyState === WebSocket.OPEN) p.send(JSON.stringify(mac));
    },
  });

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, 'http://local');
    try {
      if (req.method === 'GET' && url.pathname === '/') {
        if (url.searchParams.get('k') !== key) {
          res.writeHead(403);
          return res.end('Open the viewer with the link devbridge printed.');
        }
        const html = fs.readFileSync(VIEWER_HTML, 'utf8')
          .replace('__KEY__', key)
          .replace('__DEVICE__', JSON.stringify(device || ''))
          .replace('__QUALITY__', JSON.stringify(quality || 'balanced'));
        res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' });
        return res.end(html);
      }

      if (!url.pathname.startsWith('/api/')) {
        res.writeHead(404);
        return res.end();
      }
      // Blocks other local programs and web pages from driving your simulator.
      if ((req.headers['x-devbridge-key'] || url.searchParams.get('k')) !== key) {
        res.writeHead(403, { 'content-type': 'application/json' });
        return res.end('{"error":"forbidden"}');
      }
      const agentPath = url.pathname.slice(4);
      if (!ALLOWED.has(`${req.method} ${agentPath}`)) {
        res.writeHead(404, { 'content-type': 'application/json' });
        return res.end('{"error":"not found"}');
      }
      if (!session.online) {
        res.writeHead(503, { 'content-type': 'application/json' });
        return res.end(JSON.stringify({ error: mac.msg || 'Not connected to the Mac' }));
      }
      url.searchParams.delete('k');
      const qs = url.searchParams.toString();
      const upstream = await request(cfg, req.method, `${agentPath}${qs ? `?${qs}` : ''}`, {
        body: req.method === 'POST' ? req : undefined,
        headers: req.method === 'POST' ? { 'content-type': 'application/json' } : {},
      });
      upstreams.add(upstream);
      upstream.on('close', () => upstreams.delete(upstream));
      const headers = { 'cache-control': 'no-store' };
      for (const h of ['content-type', 'x-device-udid']) if (upstream.headers[h]) headers[h] = upstream.headers[h];
      res.writeHead(upstream.statusCode, headers);
      if (agentPath === '/stream') res.socket?.setNoDelay(true);
      upstream.pipe(res);
      upstream.on('error', () => res.destroy());
      res.on('close', () => upstream.destroy());
    } catch (err) {
      if (!res.headersSent) {
        res.writeHead(502, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ error: err.message }));
      } else res.end();
    }
  });

  // /api/events tells the window whether the Mac is reachable; /api/live relays
  // the window's live view to the Mac, adding the token.
  const wss = new WebSocketServer({ noServer: true, perMessageDeflate: false });
  server.on('upgrade', (req, socket, head) => {
    const url = new URL(req.url, 'http://local');
    if (!['/api/live', '/api/events'].includes(url.pathname) || url.searchParams.get('k') !== key) {
      socket.write('HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n');
      socket.destroy();
      return;
    }
    socket.setNoDelay(true);
    wss.handleUpgrade(req, socket, head, (browser) => {
      if (url.pathname === '/api/events') {
        pages.add(browser);
        browser.on('close', () => pages.delete(browser));
        browser.send(JSON.stringify(mac));
        return;
      }
      if (!session.online) {
        browser.close(mac.state === 'refused' ? 4003 : 4000, (mac.msg || 'Not connected to the Mac').slice(0, 120));
        return;
      }
      const relay = relayLive(cfg, browser, url.searchParams);
      relays.add(relay);
      browser.on('close', () => relays.delete(relay));
    });
  });

  await new Promise((resolve) => server.listen(port, '127.0.0.1', resolve));
  const { port: actualPort } = server.address();
  const link = `http://127.0.0.1:${actualPort}/?k=${key}`;
  console.log(`${color.green('✓')} Simulator window: ${color.cyan(link)}`);
  console.log(color.dim('  Keep this terminal open while you use it. Press Ctrl+C to close.'));
  if (open) openAppWindow(link);
  return { server, link };
}

// Opens the page as its own app window (no tabs or address bar) using Edge or
// Chrome, falling back to the default browser.
function openAppWindow(link) {
  const size = '--window-size=460,960';
  if (process.platform === 'win32') {
    const tryLaunch = (exe, onFail) => {
      const child = spawn('cmd', ['/c', 'start', '""', exe, `--app=${link}`, size], { stdio: 'ignore', windowsHide: true });
      child.on('close', (code) => { if (code !== 0) onFail(); });
    };
    tryLaunch('msedge', () => tryLaunch('chrome', () => spawn('cmd', ['/c', 'start', '""', link], { stdio: 'ignore' })));
  } else if (process.platform === 'darwin') {
    spawn('open', [link], { stdio: 'ignore' });
  } else {
    spawn('xdg-open', [link], { stdio: 'ignore' }).on('error', () => {});
  }
}

function relayLive(cfg, browser, params) {
  const q = new URLSearchParams();
  for (const name of ['device', 'quality']) if (params.get(name)) q.set(name, params.get(name));
  const upstream = new WebSocket(`ws://${cfg.host}:${cfg.port}/live?${q}`, {
    headers: agentHeaders(cfg),
    perMessageDeflate: false,
    handshakeTimeout: 5000,
  });
  // 4000: the Mac is unreachable (the window waits and reconnects);
  // 4003: the Mac refused this PC (the window stops and says why).
  let dropped = false;
  const drop = (code, msg) => {
    if (dropped) return;
    dropped = true;
    if (browser.readyState === WebSocket.OPEN) browser.close(code, String(msg || '').slice(0, 120));
    upstream.terminate();
  };
  const pending = [];
  upstream.on('open', () => {
    upstream._socket?.setNoDelay(true);
    heartbeat(upstream, { onDead: () => drop(4000, 'The Mac stopped answering.') });
    for (const m of pending.splice(0)) upstream.send(m);
  });
  upstream.on('message', (data, isBinary) => {
    if (browser.readyState === WebSocket.OPEN) browser.send(data, { binary: isBinary });
  });
  upstream.on('unexpected-response', (_req, res) => {
    const msg = decodeURIComponent(res.headers['x-devbridge-error'] || '') || `The Mac answered HTTP ${res.statusCode}.`;
    if (res.statusCode === 401 || res.statusCode === 403) drop(4003, msg);
    else {
      if (browser.readyState === WebSocket.OPEN) browser.send(JSON.stringify({ t: 'fatal', msg: `${msg} Update the agent on the Mac.` }));
      drop(1011, msg);
    }
  });
  upstream.on('error', (err) => drop(4000, `Can't reach the Mac: ${err.message}`));
  upstream.on('close', (code, reason) => {
    if (dropped) return;
    dropped = true;
    if (browser.readyState === WebSocket.OPEN) browser.close(code === 1005 || code === 1006 ? 4000 : code, reason);
  });
  browser.on('message', (data, isBinary) => {
    if (isBinary) return;
    if (upstream.readyState === WebSocket.OPEN) upstream.send(data.toString());
    else if (upstream.readyState === WebSocket.CONNECTING && pending.length < 100) pending.push(data.toString());
  });
  browser.on('close', () => { dropped = true; upstream.close(); });
  return { drop };
}
