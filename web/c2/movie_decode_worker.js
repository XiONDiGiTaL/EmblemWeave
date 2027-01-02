// Movie decode worker: owns the WebCodecs AV1 VideoDecoders and copies decoded frames into the shared wasm slots.
// Packet/config bytes arrive by postMessage from the bridge worker (movie_worker.js), so this worker's event loop
// may block in VideoFrame.copyTo without delaying command acknowledgements to the wasm decode worker.
'use strict';
const WM = { slots: 6, slotWords: 8, slotBase: 64, slotStride: 6 << 20 };
let mem = null;
let addr = null;
const decoders = new Map();
let movieFrameSeq = 0;
let errorCount = 0;
let hwLogged = false;
let dbg = { pkts: 0, outs: 0, copies: 0, rejects: 0, pend: 0 };

function wlog(s) { try { self.postMessage({ type: 'log', text: s }); } catch (_) {} }
function reportError(s) { errorCount++; if (errorCount <= 8) wlog('C2 PRESENTER: movie error: ' + String(s).slice(0, 300)); }
function ctrlView() { return new Int32Array(mem, addr.ctrl, 64); }
function notifyCpp() {
  const cv = ctrlView();
  try { Atomics.add(cv, 8, 1); Atomics.notify(cv, 8); } catch (_) {}
}
function doneFlush(seq) {
  const cv = ctrlView();
  try { Atomics.store(cv, 7, seq | 0); } catch (_) {}
  notifyCpp();
}
function slotOff(i) { return addr.slots + i * WM.slotStride; }
function slotView(i) { return new Int32Array(mem, addr.ctrl + (WM.slotBase + i * WM.slotWords) * 4, WM.slotWords); }
function freeSlot() {
  for (let i = 0; i < WM.slots; i++) {
    if (Atomics.load(slotView(i), 0) === 0) return i;
  }
  return -1;
}

async function pumpMovieStore(st) {
  if (st.pumping) return;
  st.pumping = true;
  try {
    while (st.pending.length) {
      if (!mem) break;
      const slot = freeSlot();
      if (slot < 0) break;
      const f = st.pending[0];
      const sv = slotView(slot);
      Atomics.store(sv, 0, 1);
      const fw = f.displayWidth || f.codedWidth, fh = f.displayHeight || f.codedHeight;
      const need = fw * fh * 3 / 2;
      if (need > WM.slotStride) {
        reportError('movie frame ' + fw + 'x' + fh + ' exceeds slot buffer');
        try { f.close(); } catch (_) {}
        st.pending.shift(); Atomics.store(sv, 0, 0); continue;
      }
      try {
        const fpf = f.format || '';
        if (fpf !== 'NV12' && fpf !== 'I420') throw new Error('unsupported decoded pixel format ' + fpf);
        const dst = new Uint8Array(mem, slotOff(slot), need);
        await f.copyTo(dst);
        const ts = Math.max(0, Number(f.timestamp || 0));
        const lo = Math.floor(ts % 4294967296);
        const hi = Math.floor(ts / 4294967296);
        Atomics.store(sv, 1, fw | 0); Atomics.store(sv, 2, fh | 0);
        Atomics.store(sv, 3, lo | 0); Atomics.store(sv, 4, hi | 0);
        Atomics.store(sv, 5, st.id | 0);
        Atomics.store(sv, 6, ++movieFrameSeq);
        Atomics.store(sv, 7, fpf === 'NV12' ? 1 : 0);
        Atomics.store(sv, 0, 2);
        notifyCpp();
      } catch (e) {
        dbg.rejects++;
        Atomics.store(sv, 0, 0);
        if (!st.errorLogged) { st.errorLogged = true; reportError('movie frame copyTo failed: ' + e); }
      }
      try { f.close(); } catch (_) {}
      st.pending.shift();
      try { Atomics.store(ctrlView(), 9, movieFrameSeq | 0); } catch (_) {}
    }
  } finally {
    st.pumping = false;
  }
  if (!st.pending.length && st.flushWait) {
    const seq = st.flushWait; st.flushWait = 0; doneFlush(seq);
  }
}

function parseAv1CodecInfo(cfg) {
  if (cfg.length >= 4 && cfg[0] === 0x81) {
    const b1 = cfg[1], b2 = cfg[2];
    const profile = (b1 >> 5) & 7, level = b1 & 31, tier = (b2 >> 7) & 1;
    const hbd = (b2 >> 6) & 1, twelve = (b2 >> 5) & 1;
    return { profile, level, tier, bitDepth: hbd ? (twelve ? 12 : 10) : 8, hasAv1C: true, obus: cfg.subarray(4) };
  }
  let profile = 0, p = 0, obus = cfg;
  while (p + 2 <= cfg.length) {
    const hdr = cfg[p++];
    if ((hdr & 0x80) !== 0) break;
    const type = (hdr >> 3) & 15;
    if (hdr & 0x04) p++;
    let len = 0, shift = 0;
    if (hdr & 0x02) {
      while (p < cfg.length) { const b = cfg[p++]; len |= (b & 0x7f) << shift; shift += 7; if (!(b & 0x80)) break; }
    } else len = cfg.length - p;
    if (type === 1 && p < cfg.length) { profile = (cfg[p] >> 5) & 7; break; }
    p += Math.max(0, len);
  }
  return { profile, level: 8, tier: 0, bitDepth: 8, hasAv1C: false, obus };
}
function makeAv1C(info, level, bitDepth, tier) {
  const hbd = bitDepth > 8 ? 1 : 0, twelve = bitDepth > 10 ? 1 : 0;
  const b1 = ((info.profile & 7) << 5) | (level & 31);
  const b2 = ((tier & 1) << 7) | (hbd << 6) | (twelve << 5) | 0x0c;
  const out = new Uint8Array(4 + info.obus.length);
  out[0] = 0x81; out[1] = b1; out[2] = b2; out[3] = 0x00; out.set(info.obus, 4);
  return out;
}

async function handleOpen(st, cfg, w, h, seq) {
  const info = parseAv1CodecInfo(cfg);
  const levels = [info.level, 8, 4, 5, 9, 13, 16, 12, 7, 15, 19, 0, 1, 2, 3, 6, 10, 11, 14, 17, 18, 20, 23, 31];
  const bds = [info.bitDepth, 8, 10];
  let chosen = null;
  const descBase = info.hasAv1C ? cfg : null;
  outer:
  for (const bd of Array.from(new Set(bds))) {
    for (const lv of Array.from(new Set(levels))) {
      const tier = info.tier || 0;
      const codec = 'av01.' + info.profile + '.' + String(lv).padStart(2, '0') + (tier ? 'H' : 'M') + '.' + (bd === 10 ? '10' : bd === 12 ? '12' : '08');
      const desc = descBase || makeAv1C(info, lv, bd, tier);
      const variants = [
        { codec, codedWidth: w, codedHeight: h, description: desc, optimizeForLatency: true, hardwareAcceleration: 'prefer-hardware' },
        { codec, codedWidth: w, codedHeight: h, optimizeForLatency: true, hardwareAcceleration: 'prefer-hardware' },
        { codec, codedWidth: w, codedHeight: h, description: desc, optimizeForLatency: true },
        { codec, codedWidth: w, codedHeight: h, optimizeForLatency: true },
      ];
      for (const config of variants) {
        try {
          const sup = await VideoDecoder.isConfigSupported(config);
          if (sup && sup.supported) { chosen = sup.config || config; break outer; }
        } catch (e) { /* try next */ }
      }
    }
  }
  if (!chosen) {
    reportError('movie: no supported AV1 decoder config for ' + w + 'x' + h + ' cfg=' + cfg.length + ' profile=' + info.profile + ' level=' + info.level + ' bitDepth=' + info.bitDepth);
    self.postMessage({ type: 'opened', seq });
    return;
  }
  try { if (st.dec.state !== 'closed') st.dec.close(); } catch (_) {}
  let outCount = 0;
  st.dec = new VideoDecoder({
    output: (frame) => {
      st.pending.push(frame);
      dbg.outs++;
      if (outCount === 0) wlog('C2 SELECT: movie first decoded frame ' + frame.codedWidth + 'x' + frame.codedHeight + ' fmt=' + frame.format + ' ts=' + frame.timestamp);
      outCount++;
      pumpMovieStore(st);
    },
    error: (e) => {
      reportError('decoder error: ' + ((e && e.message) || e));
      st.errorLogged = true;
      try { Atomics.add(ctrlView(), 10, 1); } catch (_) {}
    },
  });
  try {
    st.dec.configure(chosen);
    st.configured = true;
    try { Atomics.store(ctrlView(), 11, st.id | 0); } catch (_) {}
    wlog('C2 PRESENTER: movie decoder ' + st.id + ' configured codec=' + chosen.codec + ' ' + w + 'x' + h + ' desc=' + (chosen.description ? chosen.description.length : 0) + ' cfg=' + cfg.length + ' ha=' + (chosen.hardwareAcceleration || 'default') + ' (profile ' + info.profile + ' level ' + info.level + ' bitDepth ' + info.bitDepth + ')');
  } catch (e) {
    reportError(e);
    try { Atomics.add(ctrlView(), 10, 1); } catch (_) {}
  }
  self.postMessage({ type: 'opened', seq });
}

function handlePacket(st, bytes, lo, hi) {
  if (!st.configured || st.dec.state !== 'configured') {
    reportError('packet for unconfigured decoder ' + st.id + ' state=' + (st.dec ? st.dec.state : 'none'));
    return;
  }
  const ts = (lo >>> 0) + (hi >>> 0) * 4294967296;
  try {
    const chunk = new EncodedVideoChunk({ type: 'key', timestamp: ts, data: bytes });
    st.dec.decode(chunk);

  } catch (e) {
    reportError(e);
  }
}

function handleFlush(st, seq) {
  if (!st || !st.configured || st.dec.state !== 'configured') { doneFlush(seq); return; }
  st.flushWait = seq | 0;
  try {
    st.dec.flush().then(() => {
      pumpMovieStore(st).then(() => {
        if (st.flushWait) { const s2 = st.flushWait; st.flushWait = 0; doneFlush(s2); }
      });
    }, (e) => {
      reportError(e);
      st.flushWait = 0; doneFlush(seq);
    });
  } catch (e) { reportError(e); st.flushWait = 0; doneFlush(seq); }
}

function handleClose(st) {
  if (!st) return;
  for (const f of st.pending) { try { f.close(); } catch (_) {} }
  st.pending.length = 0;
  try { if (st.dec && st.dec.state !== 'closed') st.dec.close(); } catch (_) {}
  decoders.delete(st.id);
  if (mem && addr) {
    for (let i = 0; i < WM.slots; i++) {
      const sv = slotView(i);
      if (Atomics.load(sv, 5) === (st.id | 0) && Atomics.load(sv, 0) !== 0) {
        Atomics.store(sv, 0, 0); Atomics.store(sv, 5, 0);
      }
    }
  }
}

function ensureDecoder(id) {
  let st = decoders.get(id);
  if (!st) {
    st = { id, dec: null, configured: false, pending: [], pumping: false, flushWait: 0, errorLogged: false };
    try { st.dec = new VideoDecoder({ output: () => {}, error: () => {} }); } catch (_) {}
    decoders.set(id, st);
  }
  return st;
}

self.onmessage = (ev) => {
  const d = ev.data;
  if (!d) return;
  if (d.type === 'init') {
    mem = d.mem;
    addr = { ctrl: d.ctrl | 0, cfg: d.cfg | 0, pkt: d.pkt | 0, slots: d.slots | 0 };
    // Retry storing pending frames whenever slots free up: WebCodecs stops emitting output when its outstanding frame pool fills
    // (pending frames are not closed yet), so without this periodic retry the decode stalls once all slots are in use.
    setInterval(() => {
      for (const st of decoders.values()) {
        if (st.pending.length || st.flushWait) pumpMovieStore(st);
      }
    }, 1);
    wlog('C2 PRESENTER: movie worker ready ctrl=0x' + addr.ctrl.toString(16) + ' WebCodecs=' + (typeof VideoDecoder !== 'undefined'));
  } else if (d.type === 'open') {
    const st = ensureDecoder(d.id | 0);
    handleOpen(st, d.cfg, d.w | 0, d.h | 0, d.seq | 0).catch((e) => { reportError(e); self.postMessage({ type: 'opened', seq: d.seq | 0 }); });
  } else if (d.type === 'packet') {
    const st = ensureDecoder(d.id | 0);
    handlePacket(st, d.bytes, d.lo, d.hi);
  } else if (d.type === 'flush') {
    const st = decoders.get(d.id | 0);
    handleFlush(st, d.seq | 0);
  } else if (d.type === 'close') {
    handleClose(decoders.get(d.id | 0));
  }
};
