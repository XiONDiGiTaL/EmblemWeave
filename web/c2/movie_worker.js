// Movie bridge worker: polls the wasm shared command block and forwards packets/config to the decode worker
// (movie_decode_worker.js), acknowledging the wasm movie::VideoDecoder worker immediately after copying packet bytes.
// Keeping command handling off the decode worker means its VideoFrame.copyTo work cannot delay packet acks/feed.
'use strict';
let mem = null;
let addr = null;
let dec = null;
let movieLastSeq = 0;
let pendingOpen = 0;
let busy = false;

function wlog(s) { try { self.postMessage({ type: 'log', text: s }); } catch (_) {} }

function poll() {
  if (!mem || !addr || busy) return;
  busy = true;
  try {
    const cv = new Int32Array(mem, addr.ctrl, 64);
    const seq = Atomics.load(cv, 0);
    if (seq !== movieLastSeq && !pendingOpen) {
      movieLastSeq = seq;
      const type = Atomics.load(cv, 2), id = Atomics.load(cv, 3) | 0, size = Atomics.load(cv, 4) >>> 0;
      const lo = Atomics.load(cv, 5), hi = Atomics.load(cv, 6);
      if (type === 1) {
        const cfg = new Uint8Array(mem, addr.cfg, Math.min(size, 4096)).slice();
        pendingOpen = seq;
        try { self.postMessage({ type: 'movieActive' }); } catch (_) {}
        dec.postMessage({ type: 'open', id, seq, cfg, w: lo, h: hi }, [cfg.buffer]);
      } else if (type === 2) {
        const bytes = new Uint8Array(mem, addr.pkt, Math.min(size, 4 << 20)).slice();
        dec.postMessage({ type: 'packet', id, seq, bytes, lo, hi }, [bytes.buffer]);
        Atomics.store(cv, 1, seq | 0); Atomics.notify(cv, 1);
      } else if (type === 3) {
        dec.postMessage({ type: 'flush', id, seq });
        Atomics.store(cv, 1, seq | 0); Atomics.notify(cv, 1);
      } else if (type === 4) {
        try { self.postMessage({ type: 'movieEnded' }); } catch (_) {}
        dec.postMessage({ type: 'close', id, seq });
        Atomics.store(cv, 1, seq | 0); Atomics.notify(cv, 1);
      } else {
        Atomics.store(cv, 1, seq | 0); Atomics.notify(cv, 1);
      }
    }
  } catch (e) {
    wlog('C2 PRESENTER: movie error: bridge poll ' + ((e && e.message) || e));
  } finally {
    busy = false;
  }
}

self.onmessage = (ev) => {
  const d = ev.data;
  if (!d) return;
  if (d.type === 'init') {
    mem = d.mem;
    addr = { ctrl: d.ctrl | 0, cfg: d.cfg | 0, pkt: d.pkt | 0, slots: d.slots | 0 };
    try {
      dec = new Worker('movie_decode_worker.js');
      dec.onmessage = (mev) => {
        const m = mev.data;
        if (!m) return;
        if (m.type === 'log') wlog(m.text);
        else if (m.type === 'opened') {
          cumAck(m.seq | 0);
        }
      };
      dec.onerror = (e) => wlog('C2 PRESENTER: movie error: decode worker ' + ((e && e.message) || e));
      dec.postMessage({ type: 'init', mem, ctrl: addr.ctrl, cfg: addr.cfg, pkt: addr.pkt, slots: addr.slots });
      wlog('C2 PRESENTER: movie worker ready ctrl=0x' + addr.ctrl.toString(16) + ' WebCodecs=' + (typeof VideoDecoder !== 'undefined'));
      setInterval(poll, 1);
    } catch (e) {
      wlog('C2 PRESENTER: movie error: worker init ' + ((e && e.message) || e));
    }
  }
};

function cumAck(seq) {
  try {
    if (pendingOpen === seq) pendingOpen = 0;
    const cv = new Int32Array(mem, addr.ctrl, 64);
    Atomics.store(cv, 1, seq | 0);
    Atomics.notify(cv, 1);
  } catch (_) {}
}
