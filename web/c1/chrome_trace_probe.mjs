#!/usr/bin/env node
// CDP probe that also auto-attaches to dedicated workers and prints their exceptions/stacks + console (C1 boot diagnostics).
// Usage: node chrome_trace_probe.mjs <url> [chrome.exe] [timeout-ms] [marker]
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const url = process.argv[2];
const chromePath = process.argv[3] ?? 'C:/Program Files/Google/Chrome/Application/chrome.exe';
const timeoutMs = Number(process.argv[4] ?? 60000);
const marker = process.argv[5] ?? 'NXRT PROCESS EXIT';
const port = 9600 + Math.floor(Math.random() * 400);
const profile = mkdtempSync(join(tmpdir(), 'ew-c1-trace-'));
const chrome = spawn(chromePath, [
  '--headless=new', '--enable-unsafe-webgpu', '--no-first-run', '--no-default-browser-check',
  `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, url,
], { stdio: ['ignore', 'ignore', 'pipe'] });
let chromeErr = '';
chrome.stderr.on('data', (d) => { chromeErr += d.toString(); });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function pageTarget() {
  const end = Date.now() + 15000;
  while (Date.now() < end) {
    try {
      const res = await fetch(`http://127.0.0.1:${port}/json/list`);
      const list = await res.json();
      const page = list.find((t) => t.type === 'page' && t.webSocketDebuggerUrl);
      if (page) return page;
    } catch {}
    await sleep(100);
  }
  throw new Error('DevTools endpoint did not come up');
}
let ws;
try {
  const target = await pageTarget();
  ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true });
    ws.addEventListener('error', reject, { once: true });
  });
  let nextId = 1;
  const pending = new Map();
  const events = [];
  let mainSession = null;
  let fatal = false;
  const sendOn = (sessionId, method, params = {}, timeoutMs = 10000) => new Promise((resolve) => {
    const id = nextId++;
    const msg = { id, method, params };
    if (sessionId) msg.sessionId = sessionId;
    const timer = setTimeout(() => {
      if (pending.delete(id)) {
        console.error(`cdp timeout after ${timeoutMs}ms: ${method}${sessionId ? ' session=' + sessionId : ''}`);
        resolve({ timeout: true, error: { message: 'cdp timeout' } });
      }
    }, timeoutMs);
    pending.set(id, (m) => { clearTimeout(timer); resolve(m); });
    ws.send(JSON.stringify(msg));
  });
  const send = (method, params = {}) => sendOn(mainSession, method, params);
  const fmtStack = (st) => {
    if (!st?.callFrames) return '';
    return st.callFrames.slice(0, 12).map((f) => `${f.functionName || '(anon)'}@${f.url || ''}:${f.lineNumber}:${f.columnNumber}`).join('\n    ');
  };
  ws.addEventListener('message', (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); return; }
    if (msg.method === 'Target.attachedToTarget') {
      const { sessionId, targetInfo } = msg.params;
      events.push(`[attached] ${targetInfo.type} ${targetInfo.url} session=${sessionId}`);
      sendOn(sessionId, 'Runtime.enable');
      sendOn(sessionId, 'Log.enable');
      sendOn(sessionId, 'Runtime.runIfWaitingForDebugger');
      return;
    }
    if (msg.method === 'Runtime.exceptionThrown') {
      fatal = true;
      const d = msg.params.exceptionDetails;
      const ex = d.exception;
      const desc = ex?.description ?? ex?.value ?? '';
      events.push(`[exception${msg.sessionId ? ' worker' : ''}] ${d.text || ''} ${String(desc).slice(0, 1200)}\n    stack: ${fmtStack(d.stackTrace)}\n    detail: ${JSON.stringify({description: ex?.description, value: ex?.value, className: ex?.className, preview: ex?.preview}).slice(0, 1200)}`);
      if (ex?.className === 'CppException' && ex?.preview?.properties) {
        const ep = ex.preview.properties.find((q) => q.name === 'excPtr');
        if (ep) {
          const expr = `(() => { try { const e = ${Number(ep.value)}; const tp = Number(HEAPU64[(e - 40) / 8]); const np = Number(HEAPU64[tp / 8 + 1]); let name = ''; try { name = UTF8ToString(np); } catch (_) {} return JSON.stringify({e, tp, np, name}); } catch (err) { return 'ERR ' + err; } })()`;
          sendOn(msg.sessionId, 'Runtime.evaluate', { expression: expr, returnByValue: true }).then((r) => events.push('[exc-type] ' + JSON.stringify(r).slice(0, 600)));
        }
      }
    } else if (msg.method === 'Runtime.consoleAPICalled') {
      const p = msg.params;
      const text = (p.args || []).map((a) => (a.value !== undefined ? String(a.value) : (a.description ?? a.type))).join(' ');
      if (/error|exception|trap|RuntimeError|abort/i.test(text) || p.type === 'error') {
        events.push(`[console.${p.type}${msg.sessionId ? ' worker' : ''}] ${text.slice(0, 1200)}`);
      }
    } else if (msg.method === 'Log.entryAdded') {
      const e = msg.params.entry;
      if (e.level === 'error' || /trap|RuntimeError/i.test(e.text)) events.push(`[log.${e.level}] ${e.text}`);
    }
  });
  const init = await sendOn(null, 'Runtime.enable');
  mainSession = undefined;
  // Auto-attaching to the ~45 Emscripten pthread workers can starve page-target Runtime.evaluate in Chrome;
  // pass "noattach" as argv[6] to poll the page only.
  if (process.argv[6] !== 'noattach')
    await sendOn(null, 'Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: false, flatten: true });
  await sendOn(null, 'Runtime.enable');
  await sendOn(null, 'Log.enable');
  const evaluate = async (expression) => {
    const r = await sendOn(null, 'Runtime.evaluate', { expression, returnByValue: true });
    return r.result?.result?.value;
  };
  const deadline = Date.now() + timeoutMs;
  let output = '', status = '';
  while (Date.now() < deadline && !fatal) {
    output = (await evaluate("document.getElementById('output')?.value || document.getElementById('output')?.textContent || ''")) ?? '';
    status = (await evaluate("document.getElementById('status')?.textContent ?? ''")) ?? '';
    if (output.includes(marker)) break;
    await sleep(250);
  }
  if (fatal) { await sleep(600); output = (await evaluate("document.getElementById('output')?.value || document.getElementById('output')?.textContent || ''")) ?? output; status = (await evaluate("document.getElementById('status')?.textContent ?? ''")) ?? status; }
  console.log('marker_found=' + output.includes(marker));
  console.log('--- page output (full) ---');
  console.log(output);
  if (status) console.log('--- page status ---\n' + status);
  if (events.length) {
    console.log(`--- worker/page events (${events.length}, last 30) ---`);
    console.log(events.slice(-30).join('\n'));
    if (!output.includes(marker) && events.length > 30) {
      console.log('--- first 8 events ---');
      console.log(events.slice(0, 8).join('\n'));
    }
  }
} catch (err) {
  console.error(err?.stack ?? String(err));
  if (chromeErr) console.error(chromeErr.slice(-1000));
} finally {
  try { ws?.close(); } catch {}
  chrome.kill();
  await sleep(300);
  try { rmSync(profile, { recursive: true, force: true }); } catch {}
}
