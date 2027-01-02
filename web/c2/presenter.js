// C2 page-side WebGPU renderer for the NVN WebGPU back end (nvn_gpu_webgpu.cpp).
//
// The wasm game runs in a pthread worker whose main() never yields, so the worker never touches WebGPU.
// Instead it streams resolved commands over BroadcastChannel 'nxrt-nvn-webgpu':
//   {type:'batch', cmds:[...metadata...], bin:ArrayBuffer}   (textures, uploads, clears, pipelines, draws)
//   {type:'present', id}                                      (blit game window texture `id` to the canvas)
// This page keeps the WebGPU device, executes the commands in order on its own event loop and presents.
(function () {
  'use strict';
  const CHANNEL = 'nxrt-nvn-webgpu';
  // Batch binary payloads are either a transferred ArrayBuffer or a zero-copy view into the shared wasm memory ring.
  const binU8 = (bin, off, len) => (bin instanceof Uint8Array) ? bin.subarray(off, off + len) : new Uint8Array(bin, off, len);
  const binDV = (bin, off, len) => (bin instanceof Uint8Array) ? new DataView(bin.buffer, bin.byteOffset + off, len) : new DataView(bin, off, len);
  const canvas = document.getElementById('canvas');
  const out = document.getElementById('output');
  const stats = window.__nxPresenter = {
    ready: false, batches: 0, cmds: 0, uploads: 0, uploadBytes: 0, shaders: 0,
    pipes: 0, pipeErrors: 0, draws: 0, drawsSkipped: 0, presents: 0, presentsDrawn: 0,
    errors: 0, lastError: '', lastDrawError: '',
    byTarget: {}, byPipe: {}, byPipeTarget: {}, pipeDeps: {}, traceBuf: null, tableTex: 0, tableSmp: 0, tableErr: 0, tableRecycles: 0, mirrors: 0,
    pbMs: 0, subMs: 0, gpuMs: 0, batchMs: 0, maxPbMs: 0, maxGpuMs: 0, bufNew: 0, bgNew: 0,
    gpuActMs: 0, gpuActN: 0, opMs: {}, opCnt: {}, dT: { binds: 0, vbi: 0, pass: 0, set: 0, post: 0 },
    qBatchMs: 0, qPresMs: 0, presMs: 0, getTexMs: 0, presSubMs: 0, arenaWaitMs: 0,
  };
  function log(s) {
    if (window.__nxLog) window.__nxLog(s + '\n');
    else if (out) out.textContent += s + '\n';
  }
  let device = null, ctx = null, canvasFormat = null;
  let blitPipeline = null, blitSampler = null, blitRectBuf = null;
  let zeroUniform = null, zeroStorage = null, supportBuf = null, driverBuf = null, dummyVBuf = null;
  const textures = new Map();      // id -> {tex,w,h,layers,mips,fmt,dim}
  const views = new Map();         // key -> GPUTextureView
  const shaderCode = new Map();    // hash -> WGSL string
  const modules = new Map();       // hash -> GPUShaderModule | null
  const pipelines = new Map();     // id -> rec | null | { evicted:true, def } (GPU pipeline evicted from the LRU cache, rebuilt on use)
  const samplers = new Map();      // key -> GPUSampler
  const smpDefs = new Map();       // interned sampler id -> sampler tuple emitted by a `samp` command
  const smpIdCache = new Map();    // (sampler id, nearest-filter override) -> GPUSampler
  const fallbackViews = new Map(); // key -> GPUTextureView
  const pendingClears = new Map(); // viewKey -> {kind:'c'|'d', ...}
  let resourceTable = null;
  const tableSlotKeys = new Map();   // slot -> key of the resource currently placed there
  const pendingSlotKills = new Map(); // resource-table slot -> { key, tex, bytes } awaiting a batched swap to a dummy view + destroy
  let pendingSlotKillBytes = 0;
  let tableDummyView = null;
  const mirrors = new Map();         // texture id -> sample-only mirror for full-usage textures in the table
  const dirtyMirrors = new Set();    // texture ids whose resource-table mirror needs a copy before the next table-using pass
  const gbufs = new Map();           // guest storage buffer key -> { buf, cap } persistent GPU buffer
  const storageMirrors = new Map();  // texture id -> storage-capable mirror texture for compute storage image writes
  const depthMirrors = new Map();    // depth texture id -> r32float color mirror refreshed after depth render passes
  let passDepth = null;              // { id, mip, layer } of the open render pass depth attachment
  let depthRectBuf = null;
  const mirrorBlitPipes = new Map();
  let taauPipe = null, taauBgl = null, taauLayout = null, taauUniform = null, taauSampler = null, taauZeroView = null;
  let bc1Pipe = null, bc1BglLayout = null;
  const taauHist = new Map();        // dlss network id -> { w,h,texs,views,cur,valid,prevJ }
  let texGen = 0;
  let presentFrame = 0;
  let enc = null, pass = null, passKey = '', passViewKeys = new Set();
  // Consecutive compute dispatches share one compute pass: every dispatch used to begin/end its own pass, which on the
  // battle map (323 dispatches/frame) cost tens of ms of GPU pass-transition overhead.  Dawn inserts the necessary UAV
  // barriers between dispatches, so back-to-back dispatches can stay in one open pass until a render pass, copy, snapshot
  // or submit needs the encoder.
  let cpass = null, cpassPipe = null;
  // Last pipeline/bind-group/viewport state in the open render pass (skip redundant state-setting calls on repeated draws).
  let passPipe = null, passBgs = [], passDyns = [], passVp = [-1, -1, -1, -1, 2, -1], passSc = [-1, -1, -1, -1];
  let passSigRt = [], passSigDp = null, passSigRT = false;
  let encBuffers = [];             // buffers used by the open encoder, destroyed once submitted work finishes
  let chain = Promise.resolve();
  let lastBatchTiming = null;
  let pipeProf = { shader: 0, sync: 0, async: 0, n: 0 };
  let pipeProfiling = false;
  // Per-batch upload arena: instead of creating one GPUBuffer per uniform/storage/vertex/index binding on every draw
  // (hundreds of buffers per frame), slice all transient binding data out of one large buffer uploaded once per submit.
  // WebGPU forbids binding one buffer as writable storage and as anything else in the same usage scope, so keep two
  // per-batch arenas: one for uniforms/vertex/index/read-only storage, one exclusively for writable storage bindings.
  let arenaEnabled = true;
  let resSupport = null, resDriver = null, resZeroU = null, resZeroS = null;
  const EMPTY_DYNS = [];
  const _drawRes = [], _drawKind = [];
  try { arenaEnabled = !new URLSearchParams(location.search).has('noarena'); } catch (_) {}
  function makeArenaSlot(slot) {
    return [
      { name: 's' + slot + 'main', usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.STORAGE | GPUBufferUsage.VERTEX | GPUBufferUsage.INDEX | GPUBufferUsage.COPY_DST,
        buf: null, cap: 0, cpu: null, used: 0, uploaded: 0 },
      { name: 's' + slot + 'rw', usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
        buf: null, cap: 0, cpu: null, used: 0, uploaded: 0 },
      // Vertex/index staging arena, kept separate so the main/rw arenas (uniforms + storage) do not have to be sized
      // for all vertex data (and both of them previously carried a full-size CPU staging array).
      { name: 's' + slot + 'vb', usage: GPUBufferUsage.VERTEX | GPUBufferUsage.INDEX | GPUBufferUsage.COPY_DST,
        buf: null, cap: 0, cpu: null, used: 0, uploaded: 0 },
    ];
  }
  const arenaDedupe = new Map();    // per-batch blob slice -> arena allocation (avoids uploading repeated VB/IB data)
  const uniformDedupe = new Map();  // per-batch blob slice -> uniform arena allocation (C++ dedupes identical payload offsets)
  const blobRing = [null, null, null, null]; // per-batch arena slot -> { buf, cap }: whole batch blob uploaded once; aligned VB/IB slices bind into it directly
  let curBlobRec = null;
  let curArenaSlot = 0;
  // Four arena slots let the presenter encode several batches ahead while earlier submissions finish on the GPU (with two
  // slots the queue serialised every second batch on onSubmittedWorkDone, back-pressuring the wasm worker ring).
  const arenaSlots = [makeArenaSlot(0), makeArenaSlot(1), makeArenaSlot(2), makeArenaSlot(3)];
  let arenaCur = arenaSlots[0];
  let arenaSlotIdx = 0;
  const arenaDone = [Promise.resolve(), Promise.resolve(), Promise.resolve(), Promise.resolve()];
  const ARENA_MAIN = 0, ARENA_RW = 1, ARENA_VB = 2;
  // Bind-group cache + dynamic buffer offsets: draw bind groups hold canonical buffer bindings (arena buffer, offset 0,
  // fixed size) and per-draw uniform/storage slices are passed as dynamic offsets in setBindGroup.  A bind group then
  // only depends on which buffers/textures/samplers are bound, not on per-draw upload offsets, so repeated draws reuse it.
  const bgCache = new Map();       // key -> GPUBindGroup
  const cbgCache = new Map();      // compute bind group key -> GPUBindGroup (avoids per-dispatch createBindGroup churn/GC)
  const nxDebug = window.__nxDebug = window.__nxDebug || {};   // optional live toggles used from DevTools for profiling
  const snapState = window.__nxSnaps = { done: {}, results: {}, png: {} };   // mid-frame texture snapshots (__nxDebug.midSnaps)
  const objIds = new WeakMap();    // GPU object -> stable numeric id for cache keys
  let objSeq = 0;
  const transientBufs = new WeakSet();
  let bgCacheEnabled = true;
  try { if (new URLSearchParams(location.search).has('nocache')) bgCacheEnabled = false; } catch (_) {}
  let dynUniformBudget = 8, dynStorageBudget = 6;
  let ackSeqMax = 0;
  let syncBlockAddr = 0, gpuSyncSeq = 0, gpuSyncChain = Promise.resolve();
  const curBatchGbufSync = new Map();   // persistent storage buffer key -> size written by dispatches in the current batch
  function ackBatch(seq, addr) {
    if (!seq || !addr) return;
    const s = seq >>> 0;
    if (s <= ackSeqMax) return;
    ackSeqMax = s;
    try {
      const wm = window.__nxWasmMemory;
      if (wm && wm.buffer && addr < wm.buffer.byteLength) {
        const av = new Int32Array(wm.buffer, addr, 1);
        Atomics.store(av, 0, s | 0);
        Atomics.notify(av, 0, 1);
      }
    } catch (_) {}
  }
  function objId(o) {
    if (!o) return 0;
    let id = objIds.get(o);
    if (!id) { id = ++objSeq; objIds.set(o, id); }
    return id;
  }
  function clearBgCache(why) {
    if (bgCache.size > 0) { bgCache.clear(); stats.bgClear = (stats.bgClear || 0) + 1; stats.bgClearWhy = why; }
    if (cbgCache.size > 0) { cbgCache.clear(); stats.cbgClear = (stats.cbgClear || 0) + 1; }
  }
  function staticBinding(r) {
    const off = r.offset || 0, dyn = r.dyn || 0;
    return (off || dyn) ? { buffer: r.buffer, offset: off + dyn, size: r.size } : r;
  }

  // ---- web input: page keyboard/gamepad -> shared wasm memory (g_web_input_state) polled by the HID service ----
  let inputAddr = 0;
  const inputDown = new Set();
  let inputHooked = false;
  const lastInput = { bits: 0, lx: 0, ly: 0, rx: 0, ry: 0 };
  let autoAPeriod = 0, autoANext = 0, autoARelease = 0, autoAStopMovie = false, movieActive = false, skipMovie = false;
  try { autoAPeriod = Number(new URLSearchParams(location.search).get('autoa') || 0); } catch (_) {}
  try { autoAStopMovie = new URLSearchParams(location.search).has('autoa_stop_movie'); } catch (_) {}
  try { skipMovie = new URLSearchParams(location.search).has('skipmovie'); } catch (_) {}
  // Keyboard bindings + analog deadzone are configurable from the launcher UI (boot_shell.html):
  //   localStorage['emblemweave.config.v1'] = { bindings: { A: ['Enter', ...], ... }, deadzone: 0.18, gamepad: true, ... }
  // The launcher pushes changes through window.__nxInputConfig(cfg); this file also loads the stored config itself so
  // direct ?autostart=1 launches use the saved bindings without the launcher script.
  const INPUT_CFG_KEY = 'emblemweave.config.v1';
  const BIT_CONTROLS = {
    A: 0, B: 1, X: 2, Y: 3, L3: 4, R3: 5, L: 6, R: 7, ZL: 8, ZR: 9, PLUS: 10, MINUS: 11,
    DPAD_LEFT: 12, DPAD_UP: 13, DPAD_RIGHT: 14, DPAD_DOWN: 15,
  };
  const DEFAULT_INPUT_BINDINGS = {
    A: ['Enter', 'NumpadEnter', 'Space', 'KeyZ'],
    B: ['KeyX', 'Backspace', 'Escape'],
    X: ['KeyC'],
    Y: ['KeyV'],
    L3: ['KeyL'],
    R3: ['KeyP'],
    L: ['KeyQ'],
    R: ['KeyE'],
    ZL: ['KeyR'],
    ZR: ['KeyF'],
    PLUS: ['Equal', 'NumpadAdd'],
    MINUS: ['Minus', 'NumpadSubtract'],
    DPAD_LEFT: ['ArrowLeft'],
    DPAD_UP: ['ArrowUp'],
    DPAD_RIGHT: ['ArrowRight'],
    DPAD_DOWN: ['ArrowDown'],
    LS_UP: ['KeyW'],
    LS_DOWN: ['KeyS'],
    LS_LEFT: ['KeyA'],
    LS_RIGHT: ['KeyD'],
    RS_UP: [],
    RS_DOWN: [],
    RS_LEFT: [],
    RS_RIGHT: [],
  };
  function defaultInputBindings() {
    const b = {};
    for (const k of Object.keys(DEFAULT_INPUT_BINDINGS)) b[k] = DEFAULT_INPUT_BINDINGS[k].slice();
    return b;
  }
  let inputCfg = { bindings: defaultInputBindings(), deadzone: 0.18, gamepad: true };
  let boundKeyCodes = new Set();
  function parseInputCfg(raw) {
    const d = { bindings: defaultInputBindings(), deadzone: 0.18, gamepad: true };
    try {
      const c = (typeof raw === 'string') ? (raw ? JSON.parse(raw) : null) : raw;
      if (c && typeof c === 'object') {
        if (c.bindings && typeof c.bindings === 'object') {
          for (const id of Object.keys(d.bindings)) {
            const v = c.bindings[id];
            if (Array.isArray(v)) d.bindings[id] = v.filter((x) => typeof x === 'string' && x.length > 0);
            else if (typeof v === 'string' && v.length > 0) d.bindings[id] = [v];
          }
        }
        if (typeof c.deadzone === 'number' && isFinite(c.deadzone)) d.deadzone = Math.min(0.5, Math.max(0, c.deadzone));
        if (typeof c.gamepad === 'boolean') d.gamepad = c.gamepad;
      }
    } catch (_) {}
    return d;
  }
  function applyInputCfg(raw) {
    inputCfg = parseInputCfg(raw);
    boundKeyCodes = new Set();
    for (const id of Object.keys(inputCfg.bindings)) for (const k of inputCfg.bindings[id]) boundKeyCodes.add(k);
  }
  try { applyInputCfg(localStorage.getItem(INPUT_CFG_KEY) || null); } catch (_) { applyInputCfg(null); }
  window.__nxInputConfig = function (cfg) { applyInputCfg(cfg); };
  window.__nxClearInput = function () { inputDown.clear(); };
  window.__nxInputDebug = function () { return { addr: inputAddr, bits: lastInput.bits, lx: lastInput.lx, ly: lastInput.ly, rx: lastInput.rx, ry: lastInput.ry }; };
  function anyKeyDown(id) {
    const a = inputCfg.bindings[id];
    if (!a) return false;
    for (let i = 0; i < a.length; i++) if (inputDown.has(a[i])) return true;
    return false;
  }
  function writeInputState() {
    if (!inputAddr) return;
    const wm = window.__nxWasmMemory;
    const inputMem = wm && wm.buffer;
    if (!inputMem) return;
    let bits = 0, lx = 0, ly = 0, rx = 0, ry = 0;
    if (!window.__nxInputBlocked) {
      for (const id in BIT_CONTROLS) { if (anyKeyDown(id)) bits |= (1 << BIT_CONTROLS[id]); }
      // Left stick: dedicated stick keys plus the D-pad keys (the board is digital; D-pad also drives the axis like the
      // original WASD + arrow handling). Right stick comes from its own bindings (empty by default).
      const sl = (anyKeyDown('LS_RIGHT') || anyKeyDown('DPAD_RIGHT') ? 1 : 0) - (anyKeyDown('LS_LEFT') || anyKeyDown('DPAD_LEFT') ? 1 : 0);
      const sv = (anyKeyDown('LS_UP') || anyKeyDown('DPAD_UP') ? 1 : 0) - (anyKeyDown('LS_DOWN') || anyKeyDown('DPAD_DOWN') ? 1 : 0);
      lx = sl * 30000; ly = sv * 30000;
      const rl = (anyKeyDown('RS_RIGHT') ? 1 : 0) - (anyKeyDown('RS_LEFT') ? 1 : 0);
      const rv = (anyKeyDown('RS_UP') ? 1 : 0) - (anyKeyDown('RS_DOWN') ? 1 : 0);
      rx = rl * 30000; ry = rv * 30000;
      if (autoAPeriod > 0 && !(autoAStopMovie && movieActive) && !nxDebug.autoAOff) {
        const now = performance.now();
        if (autoANext === 0) autoANext = now + 1200;
        if (now >= autoANext) { autoARelease = now + 140; autoANext = now + autoAPeriod * 1000; }
        if (now < autoARelease) bits |= 1;
      }
      if (skipMovie && movieActive) {
        // taps Plus (+) while the movie plays: Fire Emblem movies are skipped with Start/Plus
        const now = performance.now();
        if (autoANext === 0) autoANext = now + 600;
        if (now >= autoANext) { autoARelease = now + 120; autoANext = now + 1000; }
        if (now < autoARelease) bits |= (1 << 10);
      }
      try {
        if (inputCfg.gamepad && navigator.getGamepads) {
          const gp = Array.from(navigator.getGamepads()).find(g => g && g.connected);
          if (gp) {
            // W3C "standard" gamepad mapping: 0=A(bottom) 1=B(right) 2=X(left) 3=Y(top), 4=LB 5=RB 6=LT 7=RT,
            // 8=Back/Select 9=Start, 10=L3 11=R3, 12=D-pad up 13=down 14=left 15=right.
            // Bits written to g_web_input_state[0] use the Switch HID button order from hid.cpp:
            // 0 A, 1 B, 2 X, 3 Y, 4 L3, 5 R3, 6 L, 7 R, 8 ZL, 9 ZR, 10 Plus, 11 Minus, 12 Left, 13 Up, 14 Right, 15 Down.
            // Switch Pro / Joy-Con report positional "standard" indices (bottom=B, right=A, left=Y, top=X):
            // swap the face buttons so the printed labels match the game's A/B/X/Y prompts.
            const sw = /nintendo|switch|joy-?con|pro controller|057e/i.test(gp.id || '');
            const face = sw ? [1, 0, 3, 2] : [0, 1, 2, 3];
            const bmap = [face[0], face[1], face[2], face[3], 6, 7, 8, 9, 11, 10, 4, 5, 13, 15, 12, 14];
            const nb = gp.buttons ? gp.buttons.length : 0;
            for (let i = 0; i < bmap.length && i < nb; i++) {
              const b = gp.buttons[i];
              if (b && (b.pressed || (b.value || 0) > 0.5)) bits |= (1 << bmap[i]);
            }
            const dzv = inputCfg.deadzone;
            const axis = (v) => {
              v = Number(v) || 0;
              const a = Math.abs(v);
              if (a <= dzv) return 0;
              return (v < 0 ? -1 : 1) * Math.min(1, (a - dzv) / (1 - dzv));
            };
            const ax = gp.axes || [];
            lx = Math.round(axis(ax[0]) * 32767); ly = -Math.round(axis(ax[1]) * 32767);
            rx = Math.round(axis(ax[2]) * 32767); ry = -Math.round(axis(ax[3]) * 32767);
            if (ly < -16000) bits |= (1 << 13); if (ly > 16000) bits |= (1 << 15);
            if (lx < -16000) bits |= (1 << 12); if (lx > 16000) bits |= (1 << 14);
          }
        }
      } catch (_) {}
    }
    lastInput.bits = bits; lastInput.lx = lx; lastInput.ly = ly; lastInput.rx = rx; lastInput.ry = ry;
    try {
      const v = new Int32Array(inputMem, inputAddr, 8);
      Atomics.store(v, 0, bits | 0); Atomics.store(v, 1, 0);
      Atomics.store(v, 2, lx | 0); Atomics.store(v, 3, ly | 0);
      Atomics.store(v, 4, rx | 0); Atomics.store(v, 5, ry | 0);
    } catch (_) {}
  }
  function attachInputSab(addr) {
    if (!addr) return;
    if (inputAddr === addr) return;
    inputAddr = addr;
    if (inputHooked) return;
    inputHooked = true;
    window.addEventListener('keydown', (e) => {
      if (window.__nxInputBlocked) return;
      if (!boundKeyCodes.has(e.code)) return;
      // F1 is the launcher's in-game menu hotkey; never let a stored binding swallow it.
      if (e.code === 'F1') return;
      if (!e.repeat) inputDown.add(e.code);
      e.preventDefault(); writeInputState();
    });
    window.addEventListener('keyup', (e) => {
      inputDown.delete(e.code);
      if (window.__nxInputBlocked) return;
      if (!boundKeyCodes.has(e.code)) return;
      writeInputState(); e.preventDefault();
    });
    window.addEventListener('blur', () => { inputDown.clear(); writeInputState(); });
    setInterval(writeInputState, 16);
    writeInputState();
    const wm = window.__nxWasmMemory;
    log('C2 PRESENTER: input bridge attached at 0x' + Number(addr).toString(16) + ' wasmMem=' + (wm ? wm.buffer.byteLength : 'missing') + (autoAPeriod > 0 ? ' [autoa ' + autoAPeriod + 's]' : ''));
  }

  // ---- movies: WebCodecs AV1 decoder driven by the wasm movie::VideoDecoder worker through shared wasm memory ----------------
  const WM = { slots: 6, slotWords: 8, slotBase: 64, slotStride: 6 << 20, cfgMax: 4096, pktMax: 4 << 20 };
  let movieAddr = null;            // {ctrl,cfg,pkt,slots}
  let movieWorker = null;          // dedicated Worker running movie_worker.js (off the page main thread)
  let movieLastSeq = 0;
  const movieDecoders = new Map(); // id -> {dec, configured, pending, pumping, flushWait, errorLogged}
  let movieFrameSeq = 0;
  let movieAttached = false;
  function movieView() {
    const wm = window.__nxWasmMemory;
    const mem = wm && wm.buffer;
    if (!mem || !movieAddr) return null;
    return mem;
  }
  function movieCtrlView() {
    const mem = movieView();
    return mem ? new Int32Array(mem, movieAddr.ctrl, 64) : null;
  }
  function movieNotifyCpp() {
    const mem = movieView(); if (!mem) return;
    const cv = new Int32Array(mem, movieAddr.ctrl, 64);
    try { Atomics.add(cv, 8, 1); Atomics.notify(cv, 8); } catch (_) {}
  }
  function movieDoneFlush(st, seq) {
    const mem = movieView(); if (!mem) return;
    const cv = new Int32Array(mem, movieAddr.ctrl, 64);
    try { Atomics.store(cv, 7, seq | 0); } catch (_) {}
    movieNotifyCpp();
  }
  function slotOff(i) { return movieAddr.slots + i * WM.slotStride; }
  function slotView(mem, i) { return new Int32Array(mem, movieAddr.ctrl + (WM.slotBase + i * WM.slotWords) * 4, WM.slotWords); }
  function freeMovieSlot(mem) {
    for (let i = 0; i < WM.slots; i++) {
      const sv = slotView(mem, i);
      if (Atomics.load(sv, 0) === 0) return i;
    }
    return -1;
  }
  function movieFrameTs(v) { return v; }
  async function pumpMovieStore(st) {
    if (st.pumping) return;
    st.pumping = true;
    try {
      while (st.pending.length) {
        const mem = movieView(); if (!mem) break;
        const slot = freeMovieSlot(mem);
        if (slot < 0) break;   // C++ worker drains ready slots; poll loop retries
        const f = st.pending[0];
        const sv = slotView(mem, slot);
        Atomics.store(sv, 0, 1);
        const fw = f.displayWidth || f.codedWidth, fh = f.displayHeight || f.codedHeight;
        const need = fw * fh * 3 / 2;
        if (need > WM.slotStride) {
          reportError('movie frame ' + fw + 'x' + fh + ' exceeds slot buffer');
          f.close(); st.pending.shift(); Atomics.store(sv, 0, 0); continue;
        }
        try {
          // copyTo cannot convert to non-RGB formats explicitly; copy in the decoded frame's own pixel format (NV12 or I420).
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
          movieNotifyCpp();
        } catch (e) {
          Atomics.store(sv, 0, 0);
          if (!st.errorLogged) { st.errorLogged = true; reportError('movie frame copyTo failed: ' + e); }
        }
        try { f.close(); } catch (_) {}
        st.pending.shift();
        const cv = new Int32Array(mem, movieAddr.ctrl, 64);
        try { Atomics.store(cv, 9, movieFrameSeq | 0); } catch (_) {}
      }
    } finally {
      st.pumping = false;
    }
    if (!st.pending.length && st.flushWait) {
      const seq = st.flushWait; st.flushWait = 0; movieDoneFlush(st, seq);
    }
  }
  function parseAv1CodecInfo(cfg) {
    // Returns {profile, level, tier, bitDepth, hasAv1C, obus}
    if (cfg.length >= 4 && cfg[0] === 0x81) {
      const b1 = cfg[1], b2 = cfg[2];
      const profile = (b1 >> 5) & 7, level = b1 & 31, tier = (b2 >> 7) & 1;
      const hbd = (b2 >> 6) & 1, twelve = (b2 >> 5) & 1;
      return { profile, level, tier, bitDepth: hbd ? (twelve ? 12 : 10) : 8, hasAv1C: true, obus: cfg.subarray(4) };
    }
    // Bare OBUs: find the sequence header OBU (type 1) and read seq_profile (first 3 bits of its payload).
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
  async function handleMovieOpen(st, size, w, h) {
    const mem = movieView(); if (!mem) return;
    const cfg = new Uint8Array(mem, movieAddr.cfg, Math.min(size, WM.cfgMax)).slice();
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
        const variants = [];
        if (descBase) variants.push({ codec, codedWidth: w, codedHeight: h, description: descBase, optimizeForLatency: true, hardwareAcceleration: 'prefer-hardware' });
        else variants.push({ codec, codedWidth: w, codedHeight: h, description: makeAv1C(info, lv, bd, tier), optimizeForLatency: true, hardwareAcceleration: 'prefer-hardware' });
        variants.push({ codec, codedWidth: w, codedHeight: h, optimizeForLatency: true, hardwareAcceleration: 'prefer-hardware' });
        if (descBase) variants.push({ codec, codedWidth: w, codedHeight: h, description: descBase, optimizeForLatency: true });
        else variants.push({ codec, codedWidth: w, codedHeight: h, description: makeAv1C(info, lv, bd, tier), optimizeForLatency: true });
        variants.push({ codec, codedWidth: w, codedHeight: h, optimizeForLatency: true });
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
      return;
    }
    if (!stats.movieHwLogged) {
      stats.movieHwLogged = true;
      for (const ha of ['prefer-hardware', 'no-preference', 'prefer-software']) {
        try {
          const s = await VideoDecoder.isConfigSupported(Object.assign({}, chosen, { hardwareAcceleration: ha }));
          log('C2 PRESENTER: AV1 support ha=' + ha + ' supported=' + !!(s && s.supported));
        } catch (e) { log('C2 PRESENTER: AV1 support ha=' + ha + ' threw ' + e); }
      }
    }
    try {
      if (st.dec.state !== 'closed') st.dec.close();
    } catch (_) {}
    let outCount = 0;
    st.dec = new VideoDecoder({
      output: (frame) => {
        st.pending.push(frame);
        if (outCount === 0) log('C2 SELECT: movie first decoded frame ' + frame.codedWidth + 'x' + frame.codedHeight + ' fmt=' + frame.format + ' ts=' + frame.timestamp);
        outCount++;
        stats.movieOut = (stats.movieOut || 0) + 1;
        if (st.submitTimes && st.submitTimes.has(frame.timestamp)) {
          const lat = Math.round(performance.now() - st.submitTimes.get(frame.timestamp));
          st.submitTimes.delete(frame.timestamp);
          stats.movieLat = (stats.movieLat || 0) + lat;
          stats.movieLatN = (stats.movieLatN || 0) + 1;
        }
        if (stats.movieOut % 30 === 0) log('C2 MOVIE: out=' + stats.movieOut + ' t=' + Math.round(performance.now()) + ' q=' + st.dec.decodeQueueSize + ' pending=' + st.pending.length + ' avgLat=' + (stats.movieLatN ? Math.round(stats.movieLat / stats.movieLatN) : -1) + ' packets=' + (stats.moviePkts || 0));
        pumpMovieStore(st);
      },
      error: (e) => {
        movieErrors(e);
        st.errorLogged = true;
        try { const cv = movieCtrlView(); if (cv) Atomics.add(cv, 10, 1); } catch (_) {}
      },
    });
    try {
      st.dec.configure(chosen);
      st.configured = true;
      const cv = movieCtrlView(); if (cv) Atomics.store(cv, 11, st.id | 0);
      log('C2 PRESENTER: movie decoder ' + st.id + ' configured codec=' + chosen.codec + ' ' + w + 'x' + h + ' desc=' + (chosen.description ? chosen.description.length : 0) + ' cfg=' + cfg.length + ' ha=' + (chosen.hardwareAcceleration || 'default') + ' (profile ' + info.profile + ' level ' + info.level + ' bitDepth ' + info.bitDepth + ')');
    } catch (e) {
      movieErrors(e);
      try { const cv = movieCtrlView(); if (cv) Atomics.add(cv, 10, 1); } catch (_) {}
    }
  }
  function movieErrors(e) {
    const msg = (e && e.message) || String(e);
    stats.movieErrors = (stats.movieErrors || 0) + 1;
    if (stats.movieErrors <= 8) log('C2 PRESENTER: movie error: ' + msg.slice(0, 300));
  }
  function handleMoviePacket(st, size, lo, hi) {
    if (!st.configured || st.dec.state !== 'configured') {
      movieErrors('packet for unconfigured decoder ' + st.id + ' state=' + st.dec.state);
      return;
    }
    const mem = movieView(); if (!mem) return;
    if (size > WM.pktMax) { movieErrors('packet too large ' + size); return; }
    const bytes = new Uint8Array(mem, movieAddr.pkt, size).slice();
    const ts = (lo >>> 0) + (hi >>> 0) * 4294967296;
    try {
      const chunk = new EncodedVideoChunk({ type: 'key', timestamp: ts, data: bytes });
      if (!st.submitTimes) st.submitTimes = new Map();
      st.submitTimes.set(ts, performance.now());
      stats.moviePkts = (stats.moviePkts || 0) + 1;
      st.dec.decode(chunk);
    } catch (e) {
      movieErrors(e);
    }
  }
  function handleMovieFlush(st, seq) {
    if (!st || !st.configured || st.dec.state !== 'configured') { if (st) movieDoneFlush(st, seq); return; }
    st.flushWait = seq | 0;
    try {
      st.dec.flush().then(() => {
        // all outputs have been delivered to output(); pumpMovieStore completes the flush once they are in slots
        pumpMovieStore(st).then(() => {
          if (st.flushWait) { const s2 = st.flushWait; st.flushWait = 0; movieDoneFlush(st, s2); }
        });
      }, (e) => {
        movieErrors(e);
        st.flushWait = 0; movieDoneFlush(st, seq);
      });
    } catch (e) { movieErrors(e); st.flushWait = 0; movieDoneFlush(st, seq); }
    if (st.flushWait && st.pending.length === 0 && !st.pumping) {
      // flush resolved synchronously before .then ran? handled by .then above; leave flushWait for pump/then.
    }
  }
  function handleMovieClose(st) {
    if (!st) return;
    for (const f of st.pending) { try { f.close(); } catch (_) {} }
    st.pending.length = 0;
    try { if (st.dec.state !== 'closed') st.dec.close(); } catch (_) {}
    movieDecoders.delete(st.id);
    const mem = movieView();
    if (mem && movieAddr) {
      for (let i = 0; i < WM.slots; i++) {
        const sv = slotView(mem, i);
        if (Atomics.load(sv, 5) === (st.id | 0) && Atomics.load(sv, 0) !== 0) {
          Atomics.store(sv, 0, 0); Atomics.store(sv, 5, 0);
        }
      }
    }
  }
  let moviePolling = false;
  function moviePoll() {
    if (movieWorker || !movieAddr || moviePolling) return;
    const mem = movieView(); if (!mem) return;
    moviePolling = true;
    try {
      const cv = new Int32Array(mem, movieAddr.ctrl, 64);
      const seq = Atomics.load(cv, 0);
      if (seq !== movieLastSeq) {
        movieLastSeq = seq;
        const type = Atomics.load(cv, 2), id = Atomics.load(cv, 3) | 0, size = Atomics.load(cv, 4) >>> 0;
        const lo = Atomics.load(cv, 5), hi = Atomics.load(cv, 6);
        let st = movieDecoders.get(id);
        if (type === 1) {
          if (!st) { st = { id, dec: null, configured: false, pending: [], pumping: false, flushWait: 0, errorLogged: false, submitTimes: new Map() }; st.dec = new VideoDecoder({ output: () => {}, error: () => {} }); movieDecoders.set(id, st); }
          // handleMovieOpen is async (isConfigSupported); it acks the command itself after configuring.
          handleMovieOpen(st, size, lo >>> 0, hi >>> 0).then(() => {
            const m2 = movieView(); if (!m2) return;
            const c2 = new Int32Array(m2, movieAddr.ctrl, 64);
            Atomics.store(c2, 1, seq | 0); Atomics.notify(c2, 1);
          });
          return;
        } else if (type === 2) {
          if (st) handleMoviePacket(st, size, lo, hi);
        } else if (type === 3) {
          if (st) handleMovieFlush(st, seq); else { const c3 = new Int32Array(mem, movieAddr.ctrl, 64); Atomics.store(c3, 7, seq | 0); }
        } else if (type === 4) {
          if (st) handleMovieClose(st);
        }
        stats.moviePollCmds = (stats.moviePollCmds || 0) + 1;
        const nowMs = performance.now();
        if (!stats.movieLastCmdT) stats.movieLastCmdT = nowMs;
        if (stats.moviePollCmds <= 4 || stats.moviePollCmds % 25 === 0) log('C2 MOVIE cmd=' + stats.moviePollCmds + ' type=' + type + ' t=' + Math.round(nowMs) + ' dt=' + Math.round(nowMs - stats.movieLastCmdT) + ' busyTasks=' + (stats.taskN || 0) + ' busyMs=' + Math.round(stats.taskBusy || 0) + ' maxTask=' + Math.round(stats.taskMax || 0) + '(' + (stats.taskMaxLabel || '') + ') polls=' + (stats.pollCalls || 0) + ' slow=' + (stats.slowTasks || 0)); stats.taskN = 0; stats.taskBusy = 0; stats.taskMax = 0; stats.pollCalls = 0; stats.slowTasks = 0;
        stats.movieLastCmdT = nowMs;
        Atomics.store(cv, 1, seq | 0); Atomics.notify(cv, 1);
      }
      // Retry storing pending frames whenever slots freed up (the worker may consume a slot without a new command).
      for (const st of movieDecoders.values()) if (st.pending.length || st.flushWait) pumpMovieStore(st);
    } catch (e) {
      movieErrors(e);
    } finally {
      moviePolling = false;
    }
  }
  function attachMovieBridge(ctrl, cfg, pkt, slots) {
    if (!ctrl) return;
    if (movieAddr && movieAddr.ctrl === ctrl) return;
    movieAddr = { ctrl: Number(ctrl), cfg: Number(cfg), pkt: Number(pkt), slots: Number(slots) };
    if (movieWorker) return;
    try {
      const wm = window.__nxWasmMemory;
      if (!wm) { reportError('movie: wasm memory not captured'); return; }
      movieWorker = new Worker('movie_worker.js');
      movieWorker.onmessage = (ev) => {
        const m = ev.data; if (!m) return;
        if (m.type === 'log') log(m.text);
        else if (m.type === 'movieActive') movieActive = true;
        else if (m.type === 'movieEnded') movieActive = false;
      };
      movieWorker.onerror = (e) => reportError('movie worker error: ' + ((e && e.message) || e));
      movieWorker.postMessage({ type: 'init', mem: wm.buffer, ctrl: movieAddr.ctrl, cfg: movieAddr.cfg, pkt: movieAddr.pkt, slots: movieAddr.slots });
      log('C2 PRESENTER: movie bridge attached ctrl=0x' + movieAddr.ctrl.toString(16) + ' WebCodecs=' + (typeof VideoDecoder !== 'undefined') + ' worker=1');
    } catch (e) { reportError('movie worker create: ' + ((e && e.stack) || e)); }
  }

  function enqueue(label, fn, tRecv) {
    chain = chain.then(async () => {
      const s0 = performance.now();
      if (tRecv) { const q = s0 - tRecv; if (label === 'batch') stats.qBatchMs += q; else if (label === 'present') stats.qPresMs += q; }
      try { await fn(); } finally {
        const d = performance.now() - s0;
        stats.taskBusy = (stats.taskBusy || 0) + d;
        stats.taskN = (stats.taskN || 0) + 1;
        if (d > (stats.taskMax || 0)) { stats.taskMax = d; stats.taskMaxLabel = label; }
        if (d > 40) {
          stats.slowTasks = (stats.slowTasks || 0) + 1;
          let extra = '';
          if (label === 'batch' && lastBatchTiming) {
            const t = lastBatchTiming;
            const top = Object.entries(t.ops).sort((a, b) => b[1] - a[1]).slice(0, 4).map(([k, v]) => k + ':' + Math.round(v)).join(',');
            const pp = t.pipe || { shader: 0, sync: 0, async: 0, n: 0 };
            extra = ' | parse=' + Math.round(t.parse) + ' arena=' + Math.round(t.arena) + ' prep=' + Math.round(t.prep) + '/' + t.prepN +
                    ' (sync=' + Math.round(pp.sync) + ' mod=' + Math.round(pp.shader) + ' asyncWaitSum=' + Math.round(pp.async) + ' pn=' + pp.n + ')' +
                    ' loop=' + Math.round(t.loop) + ' cmds=' + t.cmds + ' ops=' + top;
          }
          log('C2 SLOWTASK ' + label + ' ' + Math.round(d) + 'ms @t=' + Math.round(performance.now()) + extra);
        }
      }
    }).then(() => {
      // Keep the movie command bridge responsive while batches/presents keep the task queue busy.
      try { if (movieAddr) { stats.pollCalls = (stats.pollCalls || 0) + 1; moviePoll(); } } catch (_) {}
    }).catch((e) => {
      reportError((label || 'task') + ': ' + ((e && e.stack) || e));
    });
    return chain;
  }

  // ---- WGSL constants -------------------------------------------------------------------------------------
  const BLIT_WGSL = `
struct VsOut {
  @builtin(position) pos: vec4f,
  @location(0) uv: vec2f,
};
@vertex fn vs(@builtin(vertex_index) vi: u32) -> VsOut {
  var p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
  var o: VsOut;
  o.pos = vec4f(p[vi], 0.0, 1.0);
  o.uv = vec2f((p[vi].x + 1.0) * 0.5, 1.0 - (p[vi].y + 1.0) * 0.5);
  return o;
}
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_sampler: sampler;
@group(0) @binding(2) var<uniform> blit_rect: vec4f;
@fragment fn fs(in: VsOut) -> @location(0) vec4f {
  let uv = mix(blit_rect.xy, blit_rect.zw, in.uv);
  return textureSample(src_tex, src_sampler, uv);
}`;

  const COPY_BLIT_WGSL = BLIT_WGSL;
  // Port of the runtime's built-in temporal upscaler (extras/taau_shaders.inc, taau.comp) for the web presenter.
  // Reconstructs an unjittered image from the jittered low-res colour, depth, motion vectors, optional bias mask and the
  // previous history; the history holds linear colour + accumulated weight in alpha (rgba16f, ping-pong).
  const TAAU_WGSL = `
struct TaauPush {
  in_size: vec2f, in_base: vec2f, out_size: vec2f, jitter: vec2f,
  mv_scale: vec2f, mv_offset: vec2f, depth_base: vec2f, depth_ratio: vec2f,
  mv_base: vec2f, mv_ratio: vec2f, mask_base: vec2f, mask_ratio: vec2f,
  flags: u32, max_weight: f32,
};
@group(0) @binding(0) var<uniform> pc: TaauPush;
@group(0) @binding(1) var u_color: texture_2d<f32>;
@group(0) @binding(2) var u_hist: texture_2d<f32>;
@group(0) @binding(3) var u_hsmp: sampler;
@group(0) @binding(4) var u_depth: texture_2d<f32>;
@group(0) @binding(5) var u_motion: texture_2d<f32>;
@group(0) @binding(6) var u_mask: texture_2d<f32>;
@group(0) @binding(7) var o_hist: texture_storage_2d<rgba16float, write>;

fn maxc(c: vec3f) -> f32 { return max(max(c.r, c.g), c.b); }
fn safe_color(c0: vec3f) -> vec3f {
  let c = select(c0, vec3f(0.0), c0 != c0);
  return clamp(c, vec3f(0.0), vec3f(65000.0));
}
fn tonemap(c: vec3f, k: f32) -> vec3f { return c / (k + maxc(c)); }
fn untonemap(c: vec3f, k: f32) -> vec3f { return k * c / max(1.0 - maxc(c), 1e-6); }
fn ycocg(c: vec3f) -> vec3f {
  return vec3f(dot(c, vec3f(0.25, 0.5, 0.25)), dot(c, vec3f(0.5, 0.0, -0.5)), dot(c, vec3f(-0.25, 0.5, -0.25)));
}
fn rgb(y: vec3f) -> vec3f { return vec3f(y.x + y.y - y.z, y.x + y.z, y.x - y.y - y.z); }
fn region(t: vec2i) -> vec2i {
  return clamp(t, vec2i(0), vec2i(i32(pc.in_size.x), i32(pc.in_size.y)) - vec2i(1));
}
fn aux(base: vec2f, ratio: vec2f, t: vec2i) -> vec2i {
  return vec2i(floor(base + (vec2f(f32(t.x), f32(t.y)) + vec2f(0.5)) * ratio));
}
fn color_at(t: vec2i) -> vec3f {
  let ib = vec2i(i32(pc.in_base.x), i32(pc.in_base.y));
  return safe_color(textureLoad(u_color, ib + region(t), 0).rgb);
}
fn depth_aux(t: vec2i) -> f32 {
  return textureLoad(u_depth, aux(pc.depth_base, pc.depth_ratio, t), 0).r;
}
fn history(uv: vec2f) -> vec3f {
  let pos = uv * pc.out_size;
  let tc = floor(pos - vec2f(0.5)) + vec2f(0.5);
  let f = pos - tc;
  let w0 = f * (vec2f(-0.5) + f * (vec2f(1.0) - vec2f(0.5) * f));
  let w1 = vec2f(1.0) + f * f * (vec2f(-2.5) + vec2f(1.5) * f);
  let w2 = f * (vec2f(0.5) + f * (vec2f(2.0) - vec2f(1.5) * f));
  let w3 = f * f * (vec2f(-0.5) + vec2f(0.5) * f);
  let w12 = w1 + w2;
  let t0 = (tc - vec2f(1.0)) / pc.out_size;
  let t3 = (tc + vec2f(2.0)) / pc.out_size;
  let t12 = (tc + w2 / w12) / pc.out_size;
  var r = textureSampleLevel(u_hist, u_hsmp, vec2f(t12.x, t0.y), 0.0).rgb * (w12.x * w0.y);
  r += textureSampleLevel(u_hist, u_hsmp, vec2f(t0.x, t12.y), 0.0).rgb * (w0.x * w12.y);
  r += textureSampleLevel(u_hist, u_hsmp, t12, 0.0).rgb * (w12.x * w12.y);
  r += textureSampleLevel(u_hist, u_hsmp, vec2f(t3.x, t12.y), 0.0).rgb * (w3.x * w12.y);
  r += textureSampleLevel(u_hist, u_hsmp, vec2f(t12.x, t3.y), 0.0).rgb * (w12.x * w3.y);
  let ws = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
  return safe_color(r / ws);
}
fn clip_box(lo: vec3f, hi: vec3f, h: vec3f) -> vec3f {
  let c = vec3f(0.5) * (hi + lo);
  let e = vec3f(0.5) * (hi - lo) + vec3f(1e-5);
  let v = h - c;
  let a = abs(v / e);
  let m = max(a.x, max(a.y, a.z));
  return select(h, c + v / m, m > 1.0);
}
@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3u) {
  let opos = vec2f(f32(gid.x), f32(gid.y));
  if (opos.x >= pc.out_size.x || opos.y >= pc.out_size.y) { return; }
  let o = vec2i(i32(gid.x), i32(gid.y));
  let uv = (opos + vec2f(0.5)) / pc.out_size;
  let q = uv * pc.in_size + pc.jitter;
  let ic = vec2i(floor(q));
  let kscale = pc.out_size / pc.in_size;
  let inv = (pc.flags & 2u) != 0u;
  var lin: array<vec3f, 9>;
  var k = 0.0;
  for (var i = 0; i < 9; i = i + 1) {
    let ix = i % 3 - 1;
    let iy = i / 3 - 1;
    lin[i] = color_at(ic + vec2i(ix, iy));
    k += dot(lin[i], vec3f(0.25, 0.5, 0.25));
  }
  k = max(k / 9.0, 1e-8);
  var sum = vec3f(0.0);
  var m1 = vec3f(0.0);
  var m2 = vec3f(0.0);
  var bmin = vec3f(1e9);
  var bmax = vec3f(-1e9);
  var best = region(ic);
  var best_z = depth_aux(best);
  var wsum = 0.0;
  var wmax = 0.0;
  for (var dy = -1; dy <= 1; dy = dy + 1) {
    for (var dx = -1; dx <= 1; dx = dx + 1) {
      let t = ic + vec2i(dx, dy);
      let tc = region(t);
      let cc = tonemap(lin[(dy + 1) * 3 + dx + 1], k);
      let d = (vec2f(f32(t.x), f32(t.y)) + vec2f(0.5) - q) * kscale;
      let w = exp(-2.0 * dot(d, d));
      sum += cc * w;
      wsum += w;
      wmax = max(wmax, w);
      let y = ycocg(cc);
      m1 += y;
      m2 += y * y;
      bmin = min(bmin, y);
      bmax = max(bmax, y);
      let z = depth_aux(tc);
      var nearer = z < best_z;
      if (inv) { nearer = z > best_z; }
      if (nearer) {
        best_z = z;
        best = tc;
      }
    }
  }
  let cur = sum / max(wsum, 1e-6);
  let mean = m1 / 9.0;
  let sd = sqrt(max(m2 / 9.0 - mean * mean, vec3f(0.0)));
  let lo = max(bmin, mean - vec3f(1.25) * sd);
  let hi = min(bmax, mean + vec3f(1.25) * sd);
  var mt = aux(pc.mv_base, pc.mv_ratio, best);
  if ((pc.flags & 4u) != 0u) {
    mt = vec2i(pc.mv_base + floor((opos + vec2f(0.5)) * pc.mv_ratio));
  }
  let puv = uv + textureLoad(u_motion, mt, 0).rg * pc.mv_scale + pc.mv_offset;
  var hw = 0.0;
  var hist = cur;
  if ((pc.flags & 1u) == 0u && all(puv >= vec2f(0.0)) && all(puv <= vec2f(1.0))) {
    let hy = ycocg(tonemap(history(puv), k));
    let cy = clip_box(lo, hi, hy);
    hist = rgb(cy);
    hw = textureSampleLevel(u_hist, u_hsmp, puv, 0.0).a * clamp(1.0 - 4.0 * length(cy - hy), 0.0, 1.0);
  }
  if ((pc.flags & 8u) != 0u) {
    hw *= 1.0 - clamp(textureLoad(u_mask, aux(pc.mask_base, pc.mask_ratio, region(ic)), 0).r, 0.0, 1.0);
  }
  let total = min(hw + wmax, pc.max_weight);
  let a = select(1.0, clamp(wmax / total, 0.0, 1.0), total > 1e-6);
  textureStore(o_hist, o, vec4f(untonemap(mix(hist, cur, a), k), total));
}`;
  // NVN nvnCommandBufferDownsample resolves/downsamples a source texture into the destination.  For resolution changes
  // the hardware filters the whole source footprint; use an exact box average over each destination pixel's source
  // rectangle (also acts as a plain 1:1 resolve when the dimensions match).
  const BOX_DOWNSAMPLE_WGSL = `
struct VsOut { @builtin(position) pos: vec4f };
@vertex fn vs(@builtin(vertex_index) vi: u32) -> VsOut {
  var p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
  var o: VsOut;
  o.pos = vec4f(p[vi], 0.0, 1.0);
  return o;
}
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var<uniform> dims: vec4<u32>;
@fragment fn fs(in: VsOut) -> @location(0) vec4f {
  let sw = i32(dims.x); let sh = i32(dims.y); let dw = i32(dims.z); let dh = i32(dims.w);
  let dp = vec2<i32>(in.pos.xy);
  let x0 = clamp((dp.x * sw) / dw, 0, sw - 1);
  let x1 = clamp(((dp.x + 1) * sw + dw - 1) / dw, x0 + 1, sw);
  let y0 = clamp((dp.y * sh) / dh, 0, sh - 1);
  let y1 = clamp(((dp.y + 1) * sh + dh - 1) / dh, y0 + 1, sh);
  var acc = vec4f(0.0);
  for (var y = y0; y < y1; y++) {
    for (var x = x0; x < x1; x++) {
      acc += textureLoad(src_tex, vec2<i32>(x, y), 0);
    }
  }
  return acc / f32((x1 - x0) * (y1 - y0));
}`;
  const DEPTH_COPY_WGSL = (linear) => `
struct VsOut { @builtin(position) pos: vec4f, @location(0) uv: vec2f };
@vertex fn vs(@builtin(vertex_index) vi: u32) -> VsOut {
  var p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
  var o: VsOut;
  o.pos = vec4f(p[vi], 0.0, 1.0);
  o.uv = vec2f((p[vi].x + 1.0) * 0.5, 1.0 - (p[vi].y + 1.0) * 0.5);
  return o;
}
@group(0) @binding(0) var src_d: texture_depth_2d;
@group(0) @binding(1) var<uniform> rect: vec4f;
@fragment fn fs(in: VsOut) -> @location(0) vec4f {
  let uv = mix(rect.xy, rect.zw, in.uv);
  let dims = vec2<i32>(textureDimensions(src_d, 0));
  let maxc = dims - vec2<i32>(1, 1);
  var v: f32;
  ${linear ? `let p = uv * vec2<f32>(dims) - vec2<f32>(0.5, 0.5);
  let fl = floor(p); let f = p - fl; let i0 = vec2<i32>(fl);
  let a = textureLoad(src_d, clamp(i0, vec2<i32>(0, 0), maxc), 0);
  let b = textureLoad(src_d, clamp(i0 + vec2<i32>(1, 0), vec2<i32>(0, 0), maxc), 0);
  let c = textureLoad(src_d, clamp(i0 + vec2<i32>(0, 1), vec2<i32>(0, 0), maxc), 0);
  let d = textureLoad(src_d, clamp(i0 + vec2<i32>(1, 1), vec2<i32>(0, 0), maxc), 0);
  v = mix(mix(a, b, f.x), mix(c, d, f.x), f.y);` : `let q = clamp(vec2<i32>(floor(uv * vec2<f32>(dims))), vec2<i32>(0, 0), maxc);
  v = textureLoad(src_d, q, 0);`}
  return vec4<f32>(v, 0.0, 0.0, 1.0);
}`;
  const STORAGE_FORMATS = new Set([
    'rgba8unorm', 'rgba8snorm', 'rgba8uint', 'rgba8sint', 'rgba16uint', 'rgba16sint', 'rgba16float',
    'r32uint', 'r32sint', 'r32float', 'rg32uint', 'rg32sint', 'rg32float',
    'rgba32uint', 'rgba32sint', 'rgba32float',
  ]);
  const BLOCK_COMPRESSED = /^(bc\d|etc2|astc)/;
  function hasStencil(fmt) { return /stencil/.test(fmt || ''); }
  function makeDepthAttachment(view, recFmt, dLoad, dc, sLoad, sc) {
    const a = { view, depthLoadOp: dLoad, depthStoreOp: 'store', depthClearValue: dc };
    if (hasStencil(recFmt)) { a.stencilLoadOp = sLoad; a.stencilStoreOp = 'store'; a.stencilClearValue = sc; }
    return a;
  }

  // NVN blend func -> WebGPU blend factor. Raw NVN enum values (0 means default).
  function blendFactor(v, isSrc) {
    switch (v) {
      case 1: return 'zero';
      case 2: return 'one';
      case 3: return 'src';
      case 4: return 'one-minus-src';
      case 5: return 'src-alpha';
      case 6: return 'one-minus-src-alpha';
      case 7: return 'dst-alpha';
      case 8: return 'one-minus-dst-alpha';
      case 9: return 'dst';
      case 0xA: return 'one-minus-dst';
      case 0xB: return 'src-alpha-saturated';
      case 0x61: return 'constant';
      case 0x62: return 'one-minus-constant';
      case 0x63: return 'constant';
      case 0x64: return 'one-minus-constant';
      default: return isSrc ? 'one' : 'zero';
    }
  }
  function blendOp(v) {
    switch (v) {
      case 1: return 'add';
      case 2: return 'subtract';
      case 3: return 'reverse-subtract';
      case 4: return 'min';
      case 5: return 'max';
      default: return 'add';
    }
  }
  function makeBlend(raw) {
    // [srcRgb, dstRgb, srcA, dstA, eqRgb, eqA]
    return {
      color: { srcFactor: blendFactor(raw[0], true), dstFactor: blendFactor(raw[1], false), operation: blendOp(raw[4]) },
      alpha: { srcFactor: blendFactor(raw[2], true), dstFactor: blendFactor(raw[3], false), operation: blendOp(raw[5]) },
    };
  }

  // ---- views ---------------------------------------------------------------------------------------------
  function vkey(id, mip, mips, layer, layers, dim, fmt) {
    return id + '|' + mip + '|' + mips + '|' + layer + '|' + layers + '|' + dim + '|' + (fmt || '');
  }
  const DIM_CODE = { '2d': 0, '2d-array': 1, 'cube': 2, 'cube-array': 3, '3d': 4, '1d': 5, '1d-array': 6 };
  function getView(id, mip, mips, layer, layers, dim, fmt) {
    const rec = textures.get(id);
    if (!rec) return null;
    rec.lastUse = presentFrame;
    if (!rec.tex) ensureTex(rec);
    let ck = 0;
    if (!fmt) {
      // per-texture numeric key: (mip,mips,layer,layers,dim) fits a safe integer; avoids building a key string per bind
      ck = (((((mip | 0) * 32 + (mips | 0)) * 8192 + (layer | 0)) * 8192 + (layers | 0)) * 8 + (DIM_CODE[dim] || 0)) + 1;
      const cv = rec.vc.get(ck);
      if (cv !== undefined) return cv;
    }
    const key = fmt ? vkey(id, mip, mips, layer, layers, dim, fmt) : null;
    let v = fmt ? views.get(key) : null;
    if (v) return v;
    if (!rec.tex) return null;
    const fail = () => { if (!fmt) rec.vc.set(ck, null); return null; };
    const baseMip = Math.max(0, Math.min(rec.mips - 1, mip | 0));
    const mipCount = Math.max(1, Math.min(rec.mips - baseMip, mips | 0));
    const baseLayer = Math.max(0, Math.min(rec.layers - 1, layer | 0));
    let layerCount = Math.max(1, Math.min(rec.layers - baseLayer, layers | 0));
    if (dim === '2d' || dim === '3d') { layerCount = 1; }
    // Texture view dimension must be compatible with the underlying texture, otherwise device.createView returns an
    // invalid object (not a JS exception) and later bind groups fail.  The caller then uses getFallbackView().
    if (dim === '3d') { if (rec.dim !== '3d') return fail(); }
    else if (rec.dim === '3d') return fail();
    if (dim === 'cube' || dim === 'cube-array') {
      if (rec.w !== rec.h || rec.layers < 6 || baseLayer % 6 !== 0 || layerCount < 6 || (layerCount % 6) !== 0) return fail();
    }
    const desc = {
      dimension: dim, baseMipLevel: baseMip, mipLevelCount: mipCount,
      baseArrayLayer: dim === '3d' ? 0 : baseLayer, arrayLayerCount: dim === '3d' ? 1 : layerCount,
    };
    if (fmt) desc.format = fmt;
    try {
      v = rec.tex.createView(desc);
    } catch (e) {
      reportError('createView(' + vkey(id, mip, mips, layer, layers, dim, fmt) + ', dim=' + dim + ', layers=' + layerCount + '): ' + e);
      return fail();
    }
    if (fmt) views.set(key, v); else rec.vc.set(ck, v);
    return v;
  }

  function getFallbackView(layoutEntry) {
    let key, fmt, dim, layers, storage = false;
    if (layoutEntry.k === 'stx') {
      key = 'x|' + layoutEntry.fmt + '|' + layoutEntry.dim;
      fmt = layoutEntry.fmt;
      dim = layoutEntry.dim;
      storage = true;
    } else {
      const st = layoutEntry.st;
      key = 't|' + st + '|' + layoutEntry.dim;
      fmt = st === 'float' ? 'rgba8unorm' : st === 'unfilterable-float' ? 'rgba32float'
        : st === 'sint' ? 'rgba8sint' : st === 'uint' ? 'rgba8uint' : 'depth32float';
      dim = layoutEntry.dim;
    }
    let v = fallbackViews.get(key);
    if (v) return v;
    layers = dim === 'cube' ? 6 : dim === 'cube-array' ? 6 : dim === '2d-array' ? 2 : 1;
    const depth = dim === '3d' ? 1 : layers;
    let usage = GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST;
    if (storage) usage = GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST;
    try {
      const tex = device.createTexture({
        size: { width: dim === '3d' ? 1 : 4, height: dim === '3d' ? 1 : 4, depthOrArrayLayers: depth },
        format: fmt, mipLevelCount: 1, sampleCount: 1, dimension: dim === '3d' ? '3d' : '2d', usage,
      });
      const vd = { dimension: dim, baseMipLevel: 0, mipLevelCount: 1, baseArrayLayer: 0, arrayLayerCount: dim === '3d' ? 1 : layers };
      v = tex.createView(vd);
      fallbackViews.set(key, v);
      return v;
    } catch (e) {
      reportError('fallback view ' + key + ': ' + e);
      return null;
    }
  }

  // ---- samplers ------------------------------------------------------------------------------------------
  function getSampler(sm) {
    const key = sm.join('|');
    let s = samplers.get(key);
    if (s) return s;
    let lodMin = Math.max(0, +sm[6] || 0), lodMax = Math.max(0, +sm[7] || 32);
    if (lodMax < lodMin) lodMax = lodMin;
    const d = {
      magFilter: sm[1], minFilter: sm[0], mipmapFilter: sm[2],
      addressModeU: sm[3], addressModeV: sm[4], addressModeW: sm[5],
      lodMinClamp: lodMin, lodMaxClamp: lodMax,
      maxAnisotropy: Math.max(1, Math.min(16, Math.round(+sm[8] || 1))),
    };
    if (sm[9] && sm[9] !== 'none') d.compare = sm[9];
    try { s = device.createSampler(d); } catch (e) { reportError('createSampler: ' + e); return null; }
    samplers.set(key, s);
    return s;
  }

  function getSamplerFor(sm, nf) {
    if (!nf) return getSampler(sm || []);
    const a = (sm || []).slice();
    a[0] = a[1] = a[2] = 'nearest';
    a[8] = 1;
    return getSampler(a);
  }
  function getSamplerForId(id, nf) {
    const ck = id * 2 + (nf ? 1 : 0);
    let s = smpIdCache.get(ck);
    if (s !== undefined) return s;
    const sm = smpDefs.get(id);
    if (!sm) return null;
    s = getSamplerFor(sm, !!nf);
    smpIdCache.set(ck, s);
    return s;
  }
  function handleSamp(c) { if (c.id !== undefined && c.sm) smpDefs.set(c.id, c.sm); }
  // ---- shared buffers ------------------------------------------------------------------------------------
  function initShared() {
    zeroUniform = device.createBuffer({ label: 'zero uniform', size: 65536, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    zeroStorage = device.createBuffer({ label: 'zero storage', size: 65536, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
    dummyVBuf = device.createBuffer({ label: 'dummy vertex', size: 4096, usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST });
    device.queue.writeBuffer(zeroUniform, 0, new Uint8Array(65536));
    device.queue.writeBuffer(zeroStorage, 0, new Uint8Array(65536));
    device.queue.writeBuffer(dummyVBuf, 0, new Uint8Array(4096));
    // SupportBuffer: zeroed, render_scale[i][0] = 1.0 for all 73 slots (offsets 0xc0 + 16*i)
    supportBuf = device.createBuffer({ label: 'support buffer', size: 65536, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    {
      const b = new Uint8Array(65536);
      const dv = new DataView(b.buffer);
      for (let i = 0; i < 73; i++) dv.setFloat32(0xc0 + i * 16, 1.0, true);
      device.queue.writeBuffer(supportBuf, 0, b);
    }
    // Driver constants: 64 KiB zero with c[0]+0x610 = 64.0f (max point size)
    driverBuf = device.createBuffer({ label: 'driver constants', size: 65536, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    {
      const b = new Uint8Array(65536);
      new DataView(b.buffer).setFloat32(0x610, 64.0, true);
      device.queue.writeBuffer(driverBuf, 0, b);
    }
    resSupport = { buffer: supportBuf, offset: 0, size: 65536, dyn: 0 };
    resDriver = { buffer: driverBuf, offset: 0, size: 65536, dyn: 0 };
    resZeroU = { buffer: zeroUniform, offset: 0, size: 65536, dyn: 0 };
    resZeroS = { buffer: zeroStorage, offset: 0, size: 65536, dyn: 0 };
  }

  // ---- encoders, passes, clears -------------------------------------------------------------------------
  function endComputePass() {
    if (!cpass) return;
    try { cpass.end(); } catch (e) { reportError('cpass.end: ' + e); }
    cpass = null; cpassPipe = null;
    stats.computePasses = (stats.computePasses || 0) + 1;
  }
  function endPass() {
    if (pass) {
      const dr = passDepth;
      passDepth = null;
      try { pass.end(); } catch (e) { reportError('pass.end: ' + e); }
      pass = null;
      passKey = '';
      passViewKeys = new Set();
      passPipe = null;
      passBgs = [];
      passDyns = [];
      passVp = [-1, -1, -1, -1, 2, -1];
      passSc = [-1, -1, -1, -1];
      passSigRt = []; passSigDp = null; passSigRT = false;
      if (dr && enc) encodeDepthResolve(enc, dr.id, dr.mip, dr.layer);
    }
  }
  function submitEnc() {
    endComputePass();
    endPass();
    if (!enc) return;
    let cb;
    try { cb = enc.finish(); } catch (e) { reportError('enc.finish: ' + e); enc = null; encBuffers = []; return; }
    enc = null;
    const bufs = encBuffers;
    encBuffers = [];
    try {
      arenaUploadPending();
      device.queue.submit([cb]);
    } catch (e) { reportError('queue.submit: ' + e); }
    if (bufs.length) {
      device.queue.onSubmittedWorkDone().then(() => {
        for (const b of bufs) { try { b.destroy(); } catch (_) {} }
      }, () => {});
    }
  }
  function ensureEnc() { if (!enc) enc = device.createCommandEncoder(); }

  function flushPendingClears(filterId) {
    if (!pendingClears.size) return;
    const todo = [];
    for (const [key, pc] of pendingClears) {
      if (filterId !== undefined && !key.startsWith(filterId + '|')) continue;
      todo.push([key, pc]);
    }
    if (!todo.length) return;
    submitEnc(); // keep ordering: earlier draws finish before the clear passes
    const e = device.createCommandEncoder();
    for (const [key, pc] of todo) {
      pendingClears.delete(key);
      const [idStr, mipStr, mipsStr, layerStr, layersStr, dimStr] = key.split('|');
      const id = +idStr, mip = +mipStr, layer = +layerStr;
      const rec = textures.get(id);
      if (!rec) continue;
      const view = getView(id, mip, 1, layer, 1, '2d');
      if (!view) continue;
      try {
        if (pc.kind === 'c') {
          const p = e.beginRenderPass({
            colorAttachments: [{ view, loadOp: 'clear', storeOp: 'store', clearValue: { r: pc.r, g: pc.g, b: pc.b, a: pc.a } }],
          });
          p.end();
        } else {
          const p = e.beginRenderPass({
            colorAttachments: [],
            depthStencilAttachment: makeDepthAttachment(view, rec.fmt, pc.hd ? 'clear' : 'load', pc.depth, pc.hs ? 'clear' : 'load', pc.stencil),
          });
          p.end();
          encodeDepthResolve(e, id, mip, layer);
        }
        // Track whole-texture clears: a full clear to the same value as the resource-table mirror already holds can
        // skip the (large) mirror copy until something actually draws into the texture.
        const full = mip === 0 && layer === 0 && rec.mips === 1 && rec.layers === 1 && (rec.dim === '2d' || rec.dim === undefined);
        if (full) {
          if (pc.kind === 'c') rec.uniform = 'c:' + pc.r + ',' + pc.g + ',' + pc.b + ',' + pc.a;
          else if (pc.kind === 'd' && pc.hd && (pc.hs || !/stencil/.test(rec.fmt || ''))) rec.uniform = 'd:' + pc.depth + ':' + (pc.hs ? pc.stencil : '');
          else rec.uniform = null;
        } else rec.uniform = null;
      } catch (err) { reportError('clear pass ' + key + ': ' + err); }
    }
    try { device.queue.submit([e.finish()]); } catch (err) { reportError('clear submit: ' + err); }
  }

  // ---- pipeline building --------------------------------------------------------------------------------
  // Some Naga-translated shaders in the cache call subgroup builtins / textureSample in non-uniform control flow
  // without the WGSL directives that are required for them.
  function ensureShaderEnables(code) {
    const needSub = /\b(?:subgroup[A-Z]\w*)\s*\(/.test(code) && !/^\s*enable\s+subgroups\s*;/m.test(code);
    const needDeriv = /\btextureSample\w*\s*\(/.test(code) && !/^\s*diagnostic\s*\(\s*off\s*,\s*derivative_uniformity\s*\)\s*;/m.test(code);
    if (!needSub && !needDeriv) return code;
    const lines = code.split('\n');
    let h = 0;
    while (h < lines.length && (/^\s*\/\//.test(lines[h]) || lines[h].trim() === '')) h++;
    let e = h;
    while (e < lines.length && /^\s*enable\b[^;]*;\s*$/.test(lines[e])) e++;
    let d = e;
    while (d < lines.length && /^\s*diagnostic\b[^;]*;\s*$/.test(lines[d])) d++;
    const enables = [], diags = [];
    if (needSub) enables.push('enable subgroups;');
    if (needSub && !/subgroup_uniformity/.test(code)) diags.push('diagnostic(off, subgroup_uniformity);');
    if (needDeriv) diags.push('diagnostic(off, derivative_uniformity);');
    lines.splice(d, 0, ...diags);
    lines.splice(e, 0, ...enables);
    return lines.join('\n');
  }

  // Locate `@<kind> ... fn main(...)` and return the balanced parameter text and the index just after ')'.
  function scanShaderFn(code, kind) {
    const re = new RegExp('@' + kind + '\\b', 'g');
    let m;
    while ((m = re.exec(code))) {
      const rest = code.slice(m.index + m[0].length);
      if (!/^\s*(?:\/\/[^\n]*\n\s*|\/\*[\s\S]*?\*\/\s*)*fn\s+main\s*\(/.test(rest)) continue;
      const fm = /fn\s+main\s*\(/.exec(rest);
      let a = m.index + m[0].length + fm.index + fm[0].length, depth = 1, k = a;
      for (; k < code.length && depth > 0; k++) {
        if (code[k] === '(') depth++;
        else if (code[k] === ')') depth--;
      }
      if (depth === 0) return { params: code.slice(a, k - 1), after: k };
    }
    return null;
  }
  function zeroLiteralFor(type) {
    const t = type.replace(/\s+/g, '');
    const m = /^vec(\d)<(f32|i32|u32)>$/.exec(t);
    if (m) return t + (m[2] === 'f32' ? '(0.0)' : '(0)');
    if (t === 'f32') return '0.0';
    if (t === 'i32' || t === 'u32') return '0';
    if (t === 'bool') return 'false';
    return null;
  }
  // WebGPU requires every fragment input location to have a matching vertex output, while NVN/D3D reads zero /
  // undefined for unmatched inputs.  Add zero-valued outputs to the vertex WGSL for the missing fragment inputs.
  function patchVertexInterface(vsCode, fsCode) {
    if (!vsCode || !fsCode) return null;
    const f = scanShaderFn(fsCode, 'fragment');
    const v = scanShaderFn(vsCode, 'vertex');
    if (!f || !v) return null;
    const fin = {};
    const re = /@location\((\d+)u?\)\s*[A-Za-z_]\w*\s*:\s*([A-Za-z_]\w*(?:<[^>]*>)?)/g;
    let m;
    while ((m = re.exec(f.params))) fin[+m[1]] = m[2].trim();
    const rm = /^\s*->\s*([A-Za-z_]\w*)/.exec(vsCode.slice(v.after));
    if (!rm) return null;
    const sname = rm[1];
    const sm = new RegExp('struct\\s+' + sname + '\\s*\\{').exec(vsCode);
    if (!sm) return null;
    const b0 = sm.index + sm[0].length - 1;
    let d = 0, b1 = b0;
    for (; b1 < vsCode.length; b1++) {
      if (vsCode[b1] === '{') d++;
      else if (vsCode[b1] === '}') { d--; if (d === 0) break; }
    }
    if (d !== 0) return null;
    const sbody = vsCode.slice(b0 + 1, b1);
    const vout = new Set();
    const rv = /@location\((\d+)u?\)/g;
    while ((m = rv.exec(sbody))) vout.add(+m[1]);
    const missing = Object.keys(fin).map(Number).filter((n) => !vout.has(n)).sort((a, b) => a - b);
    if (!missing.length) return null;
    let addMembers = '';
    const addArgs = [];
    for (const loc of missing) {
      const type = fin[loc];
      const z = zeroLiteralFor(type);
      if (!z) return null;
      addMembers += '\n  @location(' + loc + 'u) nxrt_zero_' + loc + ' : ' + type + ',';
      addArgs.push(z);
    }
    let nb = sbody.replace(/\s+$/, '');
    if (!nb.endsWith(',')) nb += ',';
    let out = vsCode.slice(0, b0 + 1) + nb + addMembers + '\n' + vsCode.slice(b1);
    const retRe = new RegExp('return\\s+' + sname + '\\s*\\(', 'g');
    const rets = [];
    while ((m = retRe.exec(out))) rets.push(m);
    if (!rets.length) return null;
    const rr = rets[rets.length - 1];
    let p0 = rr.index + rr[0].length - 1, dd = 0, p1 = p0;
    for (; p1 < out.length; p1++) {
      if (out[p1] === '(') dd++;
      else if (out[p1] === ')') { dd--; if (dd === 0) break; }
    }
    if (dd !== 0) return null;
    return out.slice(0, p1) + ', ' + addArgs.join(', ') + out.slice(p1);
  }
  const patchedVsModules = new Map();

  function getModule(hash) {
    if (modules.has(hash)) return modules.get(hash);
    const rawCode = shaderCode.get(hash);
    if (!rawCode) { modules.set(hash, null); return null; }
    const code = ensureShaderEnables(rawCode);
    let m = null;
    try {
      const _sm0 = performance.now();
      m = device.createShaderModule({ label: 'nvn shader ' + hash, code });
      if (pipeProfiling) pipeProf.shader += performance.now() - _sm0;
      if (!window.__nxShaderErrSeen) window.__nxShaderErrSeen = new Set();
      if (m.getCompilationInfo) {
        m.getCompilationInfo().then((info) => {
          for (const msg of (info.messages || [])) {
            if (msg.type !== 'error') continue;
            const k = hash + ':' + msg.lineNum + ':' + msg.message.slice(0, 60);
            if (window.__nxShaderErrSeen.has(k)) continue;
            if (window.__nxShaderErrSeen.size >= 40) continue;
            window.__nxShaderErrSeen.add(k);
            stats.errors++;
            let snippet = '';
            try {
              const cl = code.split('\n');
              const parts = [];
              for (let li = Math.max(0, msg.lineNum - 3); li < Math.min(cl.length, msg.lineNum + 1); li++) parts.push((li + 1) + ':[' + String(cl[li] || '').trim().slice(0, 120) + ']');
              snippet = ' | ' + parts.join(' ');
            } catch (_) {}
            log('C2 PRESENTER: shader error ' + hash.slice(0, 28) + ' L' + msg.lineNum + ':' + msg.linePos + ' ' + String(msg.message).slice(0, 160) + snippet);
          }
        }).catch(() => {});
      }
    }
    catch (e) { reportError('createShaderModule ' + hash + ': ' + e); }
    modules.set(hash, m);
    return m;
  }

  function assignDynamicBindings(layout) {
    // WebGPU caps dynamic uniform/storage buffers per pipeline layout (typically 10/8).  Pick a safe subset of
    // per-draw buffer bindings to pass as dynamic offsets; the rest stay statically bound (and key the bind group).
    const out = new Set();
    let nu = 0, ns = 0;
    const sorted = layout.slice().sort((a, b) => (a.g - b.g) || (a.b - b.b));
    for (const e of sorted) {
      if (e.k !== 'u' || (e.g === 0 && e.b === 0) || nu >= dynUniformBudget) continue;
      out.add(e.g + ':' + e.b); nu++;
    }
    for (const e of sorted) {
      if (e.k !== 's' || ns >= dynStorageBudget) continue;
      out.add(e.g + ':' + e.b); ns++;
    }
    return out;
  }

  function layoutEntriesForGroup(layout, g, dynSet) {
    const entries = [];
    for (const e of layout) {
      if (e.g !== g) continue;
      let visibility = 0;
      if (e.vis & 1) visibility |= GPUShaderStage.VERTEX;
      if (e.vis & 2) visibility |= GPUShaderStage.FRAGMENT;
      if (e.vis & 4) visibility |= GPUShaderStage.COMPUTE;
      if (!visibility) visibility = GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT;
      const dynamic = !!(dynSet && dynSet.has(g + ':' + e.b));
      if (e.k === 'u') {
        entries.push({ binding: e.b, visibility, buffer: dynamic ? { type: 'uniform', hasDynamicOffset: true } : { type: 'uniform' } });
      } else if (e.k === 's') {
        const t = e.ro ? 'read-only-storage' : 'storage';
        entries.push({ binding: e.b, visibility, buffer: dynamic ? { type: t, hasDynamicOffset: true } : { type: t } });
      } else if (e.k === 't') entries.push({ binding: e.b, visibility, texture: { sampleType: e.st, viewDimension: e.dim } });
      else if (e.k === 'sm') entries.push({ binding: e.b, visibility, sampler: { type: e.cmp ? 'comparison' : e.nf ? 'non-filtering' : 'filtering' } });
      else if (e.k === 'stx') {
        const acc = e.acc === 'write' ? 'write-only' : e.acc === 'read' ? 'read-only' : e.acc === 'read_write' ? 'read-write' : e.acc;
        entries.push({ binding: e.b, visibility, storageTexture: { access: acc, format: e.fmt, viewDimension: e.dim } });
      }
    }
    return entries;
  }

  // Pipeline cache bound: every unique NVN program/state variant becomes a WebGPU pipeline (compiled shader + PSO) and
  // C++ only emits its `pipe` command once, so an unbounded cache grows for the whole play session.  Keep the GPU
  // pipelines of the most recently used ids and rebuild an evicted one from its stored definition when a draw/dispatch
  // needs it again (shader source strings stay in shaderCode; unused shader modules are released on eviction).
  let PIPE_LRU_MAX = 512;
  try { const q = Number(new URLSearchParams(location.search).get('pipecache') || 0); if (q >= 32) PIPE_LRU_MAX = q; } catch (_) {}
  function pipeIsLive(id) { const r = pipelines.get(id); return !!(r && !r.evicted); }
  function pruneShaderModules() {
    const used = new Set();
    const pairs = new Set();
    for (const rec of pipelines.values()) {
      if (!rec || rec.evicted || !rec.def) continue;
      const d = rec.def;
      if (d.vs) used.add(d.vs);
      if (d.fs) used.add(d.fs);
      if (d.cs) used.add(d.cs);
      if (d.vs && d.fs) pairs.add(d.vs + '|' + d.fs);
    }
    for (const k of Array.from(patchedVsModules.keys())) if (!pairs.has(k)) patchedVsModules.delete(k);
    for (const h of Array.from(modules.keys())) if (!used.has(h)) modules.delete(h);
  }
  function maybeEvictPipelines() {
    let live = 0;
    for (const rec of pipelines.values()) if (rec && !rec.evicted) live++;
    if (live <= PIPE_LRU_MAX) return;
    const cand = [];
    for (const [id, rec] of pipelines) if (rec && !rec.evicted) cand.push([id, rec]);
    cand.sort((a, b) => ((a[1].lastUse || 0) - (b[1].lastUse || 0)) || (a[0] - b[0]));
    const drop = live - Math.floor(PIPE_LRU_MAX * 0.8);
    let evicted = 0;
    for (let i = 0; i < drop && i < cand.length; i++) {
      const [id, rec] = cand[i];
      // Keep only the lightweight definition for a later rebuild; drop every GPU object reference.
      pipelines.set(id, { id, evicted: true, def: rec.def, compute: !!rec.compute, vs: rec.vs, fs: rec.fs, lastUse: rec.lastUse || 0 });
      rec.pipe = null; rec.layouts = null; rec.pipelineLayout = null; rec.layoutDyn = null; rec.dummy = null;
      rec.vbs = null; rec.targets = null; rec.dynSet = null; rec.groupPlan = null; rec.emptyGroups = null;
      evicted++;
    }
    if (!evicted) return;
    stats.pipeEvicted = (stats.pipeEvicted || 0) + evicted;
    clearBgCache('pipe evict');
    pruneShaderModules();
  }

  async function buildPipeline(c) {
    const prev = pipelines.get(c.id);
    if (prev && !prev.evicted) { stats.pipeDup = (stats.pipeDup || 0) + 1; return; }
    if (prev && prev.evicted) stats.pipeRebuilt = (stats.pipeRebuilt || 0) + 1;
    stats.pipes++;
    if (c.kind === 'compute') {
      let csMod = getModule(c.cs);
      if (!csMod) {
        stats.pipeErrors++;
        reportError('compute pipeline ' + c.id + ': missing shader module (' + c.cs + ')');
        pipelines.set(c.id, null);
        return;
      }
      let effLayout = c.layout, rtRemap = false;
      if (c.rt && c.layout.some((e) => e.g >= 3)) {
        // The experimental resource table occupies one of the four bind group slots.  Fold group 3+ into group 2 at
        // bindings 100+ so the pipeline layout needs at most 3 explicit groups + the resource table.
        effLayout = c.layout.map((e) => (e.g >= 3 ? Object.assign({}, e, { g: 2, b: 100 + e.b }) : e));
        rtRemap = true;
        const src = shaderCode.get(c.cs);
        if (src) {
          const remapped = src.replace(/@group\(\s*(\d+)u?\s*\)\s*@binding\(\s*(\d+)u?\s*\)/g, (m, gs, bs) => {
            let g = Number(gs), b = Number(bs);
            if (g >= 3) { g = 2; b = 100 + b; }
            return '@group(' + g + 'u) @binding(' + b + 'u)';
          });
          csMod = device.createShaderModule({ label: 'nvn compute rt4 ' + c.id + ' ' + c.cs, code: remapped });
        }
      }
      let maxGroup = 0;
      for (const e of effLayout) if (e.g > maxGroup) maxGroup = e.g;
      const layouts = [];
      try {
        for (let g = 0; g <= maxGroup; g++) {
          layouts.push(device.createBindGroupLayout({ label: 'nvn compute bgl ' + c.id + ' g' + g, entries: layoutEntriesForGroup(effLayout, g, false) }));
        }
      } catch (e) {
        stats.pipeErrors++;
        reportError('compute pipeline ' + c.id + ' bind group layout: ' + e);
        pipelines.set(c.id, null);
        return;
      }
      let pipe = null;
      const cSync0 = performance.now();
      try {
        const pl = device.createPipelineLayout({ label: 'nvn compute layout ' + c.id, bindGroupLayouts: layouts, usesResourceTable: !!c.rt });
        const cdesc = { label: 'nvn compute ' + c.id + ' ' + c.cs, layout: pl, compute: { module: csMod, entryPoint: c.ce || 'main' } };
        // Async creation keeps WGSL/driver compilation off the presenter thread and lets a batch compile its new
        // pipelines concurrently instead of blocking serially on each one.
        const cSync1 = performance.now();
        pipe = device.createComputePipelineAsync ? await device.createComputePipelineAsync(cdesc) : device.createComputePipeline(cdesc);
        if (pipeProfiling) { pipeProf.sync += cSync1 - cSync0; pipeProf.async += performance.now() - cSync1; pipeProf.n++; }
      } catch (e) {
        stats.pipeErrors++;
        if (stats.pipeErrors <= 16)
          log('C2 PRESENTER: cpipe ' + c.id + ' failed (' + c.cs + ', layout=' + JSON.stringify(effLayout) + '): ' + e);
        pipelines.set(c.id, null);
        return;
      }
      if (!pipe) {
        stats.pipeErrors++;
        pipelines.set(c.id, null);
        return;
      }
      pipelines.set(c.id, { id: c.id, pipe, layouts, layout: effLayout, compute: true, rt: !!c.rt, rtRemap, cs: c.cs, def: c, lastUse: presentFrame });
      if (stats.pipes <= 12 || stats.pipes % 25 === 0)
        log('C2 PRESENTER: built cpipe ' + c.id + ' ' + c.cs.slice(0, 12) + ' layout=' + JSON.stringify(c.layout.map(e => e.k + ':' + e.g + ':' + e.b + (e.st ? ':' + e.st : '') + (e.fmt ? ':' + e.fmt + ':' + e.acc : ''))));
      return;
    }
    const vsMod = getModule(c.vs), fsMod = getModule(c.fs);
    if (!vsMod || !fsMod) {
      stats.pipeErrors++;
      reportError('pipeline ' + c.id + ': missing shader module (' + c.vs + '/' + c.fs + ')');
      pipelines.set(c.id, null);
      return;
    }
    let useVsMod = vsMod;
    try {
      const patched = patchVertexInterface(shaderCode.get(c.vs), shaderCode.get(c.fs));
      if (patched) {
        const pk = c.vs + '|' + c.fs;
        let pm = patchedVsModules.get(pk);
        if (!pm) {
          pm = device.createShaderModule({ label: 'nvn vs interface ' + c.vs, code: patched });
          patchedVsModules.set(pk, pm);
        }
        useVsMod = pm;
      }
    } catch (_) {}
    let maxGroup = 0;
    for (const e of c.layout) if (e.g > maxGroup) maxGroup = e.g;
    const dynSet = assignDynamicBindings(c.layout);
    const layoutDyn = new Uint8Array(c.layout.length);
    for (let k = 0; k < c.layout.length; k++) { const e = c.layout[k]; layoutDyn[k] = ((e.k === 'u' || e.k === 's') && dynSet.has(e.g + ':' + e.b)) ? 1 : 0; }
    const layouts = [];
    try {
      for (let g = 0; g <= maxGroup; g++) {
        layouts.push(device.createBindGroupLayout({
          label: 'nvn pipeline ' + c.id + ' group ' + g,
          entries: layoutEntriesForGroup(c.layout, g, dynSet),
        }));
      }
    } catch (e) {
      stats.pipeErrors++;
      reportError('pipeline ' + c.id + ' bind group layout: ' + e);
      pipelines.set(c.id, null);
      return;
    }
    let pipelineLayout, pipe = null;
    const gSync0 = performance.now();
    const vbs = c.vbs.map((v, slot) => ({
      arrayStride: v.stride, stepMode: v.step,
      attributes: c.attrs.filter((a) => a.slot === slot).map((a) => ({ shaderLocation: a.loc, offset: a.off, format: a.fmt })),
    }));
    const targets = c.targets.map((t) => {
      if (!t) return null;
      const st = { format: t.fmt, writeMask: t.wm };
      if (t.blend) st.blend = makeBlend(t.blend);
      return st;
    });
    try {
      pipelineLayout = device.createPipelineLayout({ label: 'nvn pipeline layout ' + c.id, bindGroupLayouts: layouts, usesResourceTable: !!c.rt });
      const desc = {
        label: 'nvn pipeline ' + c.id + ' ' + c.vs + '/' + c.fs,
        layout: pipelineLayout,
        vertex: { module: useVsMod, entryPoint: c.ve || 'main', buffers: vbs },
        fragment: { module: fsMod, entryPoint: c.fe || 'main', targets },
        primitive: { topology: c.topo, cullMode: c.cull, frontFace: c.front },
        multisample: { count: 1 },
      };
      if (c.strip) desc.primitive.stripIndexFormat = c.strip;
      if (c.depth) {
        const d = c.depth;
        desc.depthStencil = {
          format: d.fmt,
          depthWriteEnabled: !!d.dw,
          depthCompare: d.dc,
          stencilFront: { compare: d.fc, failOp: d.ff, passOp: d.fp, depthFailOp: d.fd },
          stencilBack: { compare: d.bc, failOp: d.bf, passOp: d.bp, depthFailOp: d.bd },
          stencilReadMask: d.rm, stencilWriteMask: d.wm, stencilReference: d.ref,
          depthBias: d.bias, depthBiasSlopeScale: d.slope, depthBiasClamp: d.clamp,
        };
      }
      const gSync1 = performance.now();
      pipe = device.createRenderPipelineAsync ? await device.createRenderPipelineAsync(desc) : device.createRenderPipeline(desc);
      if (pipeProfiling) { pipeProf.sync += gSync1 - gSync0; pipeProf.async += performance.now() - gSync1; pipeProf.n++; }
    } catch (e) {
      stats.pipeErrors++;
      if (stats.pipeErrors <= 24)
        log('C2 PRESENTER: pipeline ' + c.id + ' failed (' + c.vs + ' + ' + c.fs + ', topo=' + c.topo + ', targets=' +
          JSON.stringify(c.targets) + ', depth=' + JSON.stringify(c.depth || null) + ', layout=' + JSON.stringify(c.layout) + '): ' + e);
      pipelines.set(c.id, null);
      return;
    }
    if (!pipe) {
      stats.pipeErrors++;
      pipelines.set(c.id, null);
      return;
    }
    const groupPlan = [];
    {
      const gm = new Map();
      c.layout.forEach((e, k) => {
        let a = gm.get(e.g);
        if (!a) { a = { g: e.g, idx: [] }; gm.set(e.g, a); groupPlan.push(a); }
        a.idx.push(k);
      });
      groupPlan.sort((a, b) => a.g - b.g);
      // Layout identity prefix is constant for the lifetime of the pipeline: precompute it once instead of building
      // objId(layout) + '|' per group per draw while assembling bind-group cache keys.
      for (const grp of groupPlan) grp.prefix = objId(layouts[grp.g]) + '|';
    }
    pipelines.set(c.id, {
      id: c.id, pipe, layouts, layout: c.layout, layoutDyn, dummy: c.dummy, vbs, targets, dynSet, groupPlan,
      vs: c.vs, fs: c.fs, rt: !!c.rt, emptyGroups: new Map(), def: c, lastUse: presentFrame,
    });
    if (stats.pipes <= 200) log('C2 PRESENTER: built pipe ' + c.id + ' ' + c.vs.slice(0, 6) + '/' + c.fs.slice(0, 6) + ' topo=' + c.topo + ' cull=' + c.cull +
        ' front=' + c.front + ' targets=' + JSON.stringify(c.targets) + ' depth=' + (c.depth ? (c.depth.fmt + ' dw=' + c.depth.dw + ' dc=' + c.depth.dc) : 'none') +
        ' vbs=' + JSON.stringify(c.vbs) + ' attrs=' + JSON.stringify(c.attrs) + ' layout=' + JSON.stringify(c.layout.map(e => e.k + ':' + e.g + ':' + e.b + (e.st ? ':' + e.st + ':' + e.dim : ''))));
  }

  // ---- command handlers ---------------------------------------------------------------------------------
  function handleShader(c) {
    shaderCode.set(c.hash, c.code);
    stats.shaders++;
  }

  function handleTex(c) {
    const old = textures.get(c.id);
    const newFull = !!c.full && !BLOCK_COMPRESSED.test(c.fmt);
    // Games routinely re-declare a render target with the same id/shape/usage every frame. Keep the existing GPU
    // texture (and its bind-group/resource-table views) instead of destroy+recreating it: less VRAM churn and no
    // per-frame table-slot invalidation.
    if (old && old.tex && old.w === c.w && old.h === c.h && old.d === (c.d || 1) && old.layers === c.layers &&
        old.mips === c.mips && old.fmt === c.fmt && old.dim === c.dim && old.full === newFull) {
      old.lastUse = presentFrame;
      old.reused = (old.reused || 0) + 1;
      stats.texReused = (stats.texReused || 0) + 1;
      return;
    }
    if (old) {
      dirtyMirrors.delete(c.id);
      log('C2 PRESENTER: RECREATE tex ' + c.id + ' old=' + old.w + 'x' + old.h + 'x' + old.layers + ' m' + old.mips + ' ' + old.fmt + ' full=' + old.full + ' new=' + c.w + 'x' + c.h + 'x' + (c.dim === '3d' ? c.d : c.layers) + ' m' + c.mips + ' ' + c.fmt + ' full=' + !!c.full + ' at present ' + stats.presents);
      if (pass) endPass();
      submitEnc();            // flush any recorded commands that may still reference the old texture
      flushPendingClears(c.id);
      for (const k of Array.from(views.keys())) if (k.startsWith(c.id + '|')) views.delete(k);
      clearBgCache('tex recreate');
      for (const k of Array.from(pendingClears.keys())) if (k.startsWith(c.id + '|')) pendingClears.delete(k);
      {
        const dm = depthMirrors.get(c.id);
        if (dm) {
          depthMirrors.delete(c.id);
          const oldDm = dm.tex;
          if (oldDm) device.queue.onSubmittedWorkDone().then(() => { try { oldDm.destroy(); } catch (_) {} }, () => {});
        }
      }
      for (const k of Array.from(readSnapshots.keys())) if (k.startsWith(c.id + '|')) {
        const s = readSnapshots.get(k);
        readSnapshots.delete(k);
        if (s) device.queue.onSubmittedWorkDone().then(() => { try { s.tex.destroy(); } catch (_) {} }, () => {});
      }
      // A resource-table slot holding the old texture's view keeps it alive until that slot is updated. Retire it into the
      // batched slot-kill list instead of leaking it into a map that is never drained.
      const slotKey = tableSlotKeys.get(c.id);
      if (!old.full && slotKey === old.tkey && old.tex) retireSlotTexture(c.id, old.tkey, old.tex, old, false);
      else if (old.tex) destroyTexLater(old.tex);
      {
        const sm = storageMirrors.get(c.id);
        if (sm) {
          storageMirrors.delete(c.id);
          if (sm.tex) destroyTexLater(sm.tex);
        }
      }
      {
        const mm = mirrors.get(c.id);
        if (mm) {
          mirrors.delete(c.id);
          if (old.full && slotKey === old.mslot && mm.tex) retireSlotTexture(c.id, old.mslot, mm.tex, old, true);
          else if (mm.tex) destroyTexLater(mm.tex);
        }
      }
      textures.delete(c.id);
    }
    let usage;
    if (BLOCK_COMPRESSED.test(c.fmt)) usage = GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST;
    else if (c.full) {
      usage = GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC;
      if (STORAGE_FORMATS.has(c.fmt)) usage |= GPUTextureUsage.STORAGE_BINDING;
    } else {
      usage = GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC;
    }
    const depthOrLayers = c.dim === '3d' ? c.d : c.layers;
    const desc = {
      label: 'nvn tex ' + c.id + ' ' + c.fmt,
      size: { width: c.w, height: c.h, depthOrArrayLayers: Math.max(1, depthOrLayers) },
      format: c.fmt, mipLevelCount: c.mips, sampleCount: 1, dimension: c.dim, usage,
    };
    if (/-srgb$/.test(c.fmt) && !/^bc/.test(c.fmt)) desc.viewFormats = [c.fmt.replace(/-srgb$/, '')];
    let tex;
    try {
      tex = device.createTexture(desc);
    } catch (e) {
      reportError('createTexture ' + c.id + ' ' + c.w + 'x' + c.h + 'x' + depthOrLayers + ' ' + c.fmt + ' mips=' + c.mips + ' dim=' + c.dim + ' full=' + !!c.full + ': ' + e);
      return;
    }
    const rec = { id: c.id, tex, desc, lastUse: presentFrame, w: c.w, h: c.h, d: c.d || 1, layers: c.layers, mips: c.mips, fmt: c.fmt, dim: c.dim, full: !!c.full && !BLOCK_COMPRESSED.test(c.fmt), gen: ++texGen, vc: new Map() };
    // Resource-table keys only depend on this record's immutable shape/generation: build them once here instead of
    // concatenating strings for every tableTex command (hundreds per frame in heavy scenes, almost all quick hits).
    rec.tkey = 't:' + c.id + ':' + rec.gen;
    rec.mkey = c.id + '|' + rec.w + '|' + rec.h + '|' + rec.d + '|' + rec.layers + '|' + rec.mips + '|' + rec.fmt;
    rec.mslot = 'm:' + c.id + ':' + rec.mkey;
    textures.set(c.id, rec);
  }

  function ensureTex(rec) {
    if (rec.tex) return rec.tex;
    try {
      rec.tex = device.createTexture(rec.desc);
      rec.vc = new Map();
      rec.uniform = null;
      stats.texRemat = (stats.texRemat || 0) + 1;
    } catch (e) {
      reportError('recreate texture ' + rec.id + ' ' + rec.w + 'x' + rec.h + ' ' + rec.fmt + ': ' + e);
      rec.tex = null;
    }
    return rec.tex;
  }
  // Full-usage render targets/depth pools hold several GB of VRAM across scenes and the game rarely finalizes them.
  // Evict allocations that have not been touched for a few hundred presented frames: a live target is referenced
  // every frame, while an old scene's shadow cascade / screen-space buffers can be recreated empty if ever used again.
  function evictIdleTextures() {
    const cutoff = presentFrame - 180;
    let evicted = 0;
    for (const [id, rec] of textures) {
      if (!rec.full || !rec.tex) continue;
      if ((rec.lastUse || 0) > cutoff) continue;
      if (dirtyMirrors.has(id)) continue;
      // A direct resource-table binding still references this texture view; leaving it allocated is safer than
      // invalidating the live slot (these are only a small subset of targets).
      if (tableSlotKeys.get(id) === rec.tkey) continue;
      const oldTex = rec.tex;
      rec.tex = null;
      rec.vc = new Map();
      rec.uniform = null;
      for (const k of Array.from(views.keys())) if (k.startsWith(id + '|')) views.delete(k);
      for (const k of Array.from(pendingClears.keys())) if (k.startsWith(id + '|')) pendingClears.delete(k);
      const dm = depthMirrors.get(id);
      if (dm) { depthMirrors.delete(id); destroyTexLater(dm.tex); }
      const sm = storageMirrors.get(id);
      if (sm) { storageMirrors.delete(id); destroyTexLater(sm.tex); }
      // The resource-table mirror duplicates this idle render target; retire it too (slot swapped to the dummy view in
      // the next batched slot-kill flush) so old scene targets do not keep their sample-only copies alive forever.
      const mm = mirrors.get(id);
      if (mm) {
        mirrors.delete(id);
        dirtyMirrors.delete(id);
        if (tableSlotKeys.get(id) === rec.mslot) retireSlotTexture(id, rec.mslot, mm.tex, rec, true);
        else destroyTexLater(mm.tex);
      }
      destroyTexLater(oldTex);
      evicted++;
    }
    if (evicted) {
      clearBgCache('evict idle');
      stats.evicted = (stats.evicted || 0) + evicted;
    }
  }

  function destroyTexLater(tex) {
    if (!tex) return;
    try { device.queue.onSubmittedWorkDone().then(() => { try { tex.destroy(); } catch (_) {} }, () => {}); } catch (_) {}
  }
  function recGpuBytes(rec) {
    const layers = rec.dim === '3d' ? (rec.d || 1) : (rec.layers || 1);
    return Math.max(1, Math.ceil(__nxFmtBpp(rec.fmt) * rec.w * rec.h * layers * (rec.mips > 1 ? 4 / 3 : 1)));
  }
  function getTableDummyView() {
    if (!tableDummyView) {
      const dt = device.createTexture({ label: 'nvn table dummy', size: { width: 1, height: 1, depthOrArrayLayers: 1 },
        format: 'rgba8unorm', mipLevelCount: 1, sampleCount: 1, dimension: '2d', usage: GPUTextureUsage.TEXTURE_BINDING });
      tableDummyView = dt.createView({ dimension: '2d', baseMipLevel: 0, mipLevelCount: 1, baseArrayLayer: 0, arrayLayerCount: 1 });
    }
    return tableDummyView;
  }
  // A texture whose view still sits in a resource-table slot cannot be freed before that slot is swapped: the slot
  // stays busy until the GPU work that referenced it completes.  Record it and reclaim it in a batch later (one queue
  // wait for many slots) instead of leaking every deleted texture into the table forever.
  function retireSlotTexture(slot, oldKey, tex, rec, isMirror) {
    if (!tex) return;
    if (!resourceTable || tableSlotKeys.get(slot) !== oldKey) { destroyTexLater(tex); return; }
    const prev = pendingSlotKills.get(slot);
    if (prev) { pendingSlotKillBytes -= prev.bytes; destroyTexLater(prev.tex); }
    const bytes = recGpuBytes(rec);
    pendingSlotKills.set(slot, { key: oldKey, tex, bytes });
    pendingSlotKillBytes += bytes;
  }
  async function flushSlotKills() {
    if (!resourceTable || !pendingSlotKills.size) return;
    if (pass) endPass();
    endComputePass();
    submitEnc();
    try { await device.queue.onSubmittedWorkDone(); } catch (e) { reportError('slot kill wait: ' + e); return; }
    const dummy = getTableDummyView();
    let n = 0, freed = 0;
    for (const [slot, ent] of Array.from(pendingSlotKills)) {
      pendingSlotKills.delete(slot); pendingSlotKillBytes -= ent.bytes;
      if (tableSlotKeys.get(slot) === ent.key) {
        try { resourceTable.remove(slot); } catch (_) {}
        try {
          resourceTable.update(slot, dummy);
          tableSlotKeys.set(slot, 'dummy:' + slot);
        } catch (e) {
          stats.slotKillErr = (stats.slotKillErr || 0) + 1;
          if (stats.slotKillErr <= 4) reportError('slot kill update ' + slot + ': ' + e);
        }
      }
      try { ent.tex.destroy(); } catch (_) {}
      n++; freed += ent.bytes;
    }
    stats.slotKills = (stats.slotKills || 0) + n;
    stats.slotKillMB = (stats.slotKillMB || 0) + freed / 1048576;
    clearBgCache('slot kill');
  }
  // The game finalized and released an NVN texture: free its GPU allocation (and any derived mirrors/snapshots).
  // Resource-table slots keep their current resource until tableSet swaps it, so those allocations are retired by key.
  function handleDelTex(c) {
    const id = c.id | 0;
    const rec = textures.get(id);
    if (!rec) return;
    if (nxDebug.trace) { stats.traceBuf = stats.traceBuf || []; stats.traceBuf.push('del' + id); }
    textures.delete(id);
    dirtyMirrors.delete(id);
    for (const k of Array.from(views.keys())) if (k.startsWith(id + '|')) views.delete(k);
    for (const k of Array.from(pendingClears.keys())) if (k.startsWith(id + '|')) pendingClears.delete(k);
    for (const k of Array.from(readSnapshots.keys())) if (k.startsWith(id + '|')) {
      const s = readSnapshots.get(k);
      readSnapshots.delete(k);
      if (s) destroyTexLater(s.tex);
    }
    const slotKey = tableSlotKeys.get(id);
    const m = mirrors.get(id);
    if (m) {
      mirrors.delete(id);
      if (rec.full && slotKey === rec.mslot) retireSlotTexture(id, rec.mslot, m.tex, rec, true); else destroyTexLater(m.tex);
    }
    const dm = depthMirrors.get(id);
    if (dm) { depthMirrors.delete(id); destroyTexLater(dm.tex); }
    const sm = storageMirrors.get(id);
    if (sm) { storageMirrors.delete(id); destroyTexLater(sm.tex); }
    if (!rec.full && slotKey === rec.tkey) retireSlotTexture(id, rec.tkey, rec.tex, rec, false); else destroyTexLater(rec.tex);
    clearBgCache('deltex');
    stats.deltex = (stats.deltex || 0) + 1;
  }
  // The C++ side released an idle persistent storage buffer: free its GPU storage (dedicated buffer or slab range).
  function handleDelBuf(c) {
    const key = typeof c.key === 'string' ? c.key : null;
    if (!key) return;
    const rec = gbufs.get(key);
    if (!rec) return;
    gbufs.delete(key);
    stats.gbufEvicted = (stats.gbufEvicted || 0) + 1;
    stats.gbufEvictedMB = (stats.gbufEvictedMB || 0) + (rec.cap || 0) / 1048576;
    gbufRelease(rec);
    clearBgCache('delbuf');
  }

  // A GPUResourceTable slot becomes reusable only after the commands that referenced its previous content have
  // completed (Dawn marks a slot busy on update and clears that only via remove + queue completion). The game
  // recycles NVN texture/sampler ids, so a slot may need to be replaced many times: flush prior recorded work,
  // remove the old binding, wait for completion, then update.
  async function tableSet(slot, resource, key, kind) {
    if (!resourceTable) return false;
    // A slot whose old mirror is in the batched slot-kill queue will become the dummy view soon; a new binding for the
    // same key must replace it now, not short-circuit as "already set".
    if (tableSlotKeys.get(slot) === key && pendingSlotKills.has(slot)) tableSlotKeys.delete(slot);
    if (tableSlotKeys.get(slot) === key) return true;
    // Replacing a slot that was already populated in an earlier batch: Dawn keeps a resource-table slot busy until the
    // recorded work that referenced it completes, so flush, remove and wait before updating (avoids failed updates and
    // validation errors from the first attempt).
    const hadPrev = tableSlotKeys.has(slot);
    const oldKey = hadPrev ? tableSlotKeys.get(slot) : undefined;
    for (let attempt = 0; attempt < 5; attempt++) {
      if (attempt > 0 || hadPrev) {
        submitEnc();
        try { resourceTable.remove(slot); } catch (e) { /* slot may already be vacant */ }
        const tw0 = performance.now();
        try { await device.queue.onSubmittedWorkDone(); } catch (e) {
          reportError('table wait for slot ' + slot + ': ' + e);
          return false;
        }
        stats.tableWaits = (stats.tableWaits || 0) + 1;
        stats.tableWaitMs = (stats.tableWaitMs || 0) + (performance.now() - tw0);
      }
      try {
        resourceTable.update(slot, resource);
        tableSlotKeys.set(slot, key);
        const pend = pendingSlotKills.get(slot);
        if (pend) { pendingSlotKills.delete(slot); pendingSlotKillBytes -= pend.bytes; destroyTexLater(pend.tex); }
        if (kind === 't') stats.tableTex++; else stats.tableSmp++;
        if ((attempt > 0 || hadPrev) && stats.tableRecycles !== undefined && stats.tableRecycles < 8) {
          stats.tableRecycles++;
          log('C2 PRESENTER: table slot ' + slot + ' recycled in ' + (attempt + (hadPrev ? 1 : 0)) + ' wait(s) key=' + key);
        }
        return true;
      } catch (e) {
        stats.tableErr++;
        if (stats.tableErr <= 10 || attempt === 4) log('C2 PRESENTER: resourceTable.update(' + slot + ') failed: ' + String(e).slice(0, 120) + ' attempt=' + attempt + ' key=' + key);
      }
    }
    reportError('table slot ' + slot + ' could not be updated key=' + key);
    return false;
  }

  function tableTexQuick(c) {
    if (!resourceTable) return true;
    const rec = textures.get(c.id);
    if (!rec || c.id >= 61440) return true;
    rec.lastUse = presentFrame;
    syncStorageMirror(c.id | 0);
    const dim = c.dim || '2d';
    if (!rec.full) {
      if (dim === 'cube' && rec.layers < 6) return true;
      return tableSlotKeys.get(c.id) === rec.tkey;
    }
    const m = mirrors.get(c.id);
    return !!(m && m.key === rec.mkey && tableSlotKeys.get(c.id) === rec.mslot && !c.cp);
  }
  async function handleTableTex(c) {
    if (!resourceTable) return;
    const rec = textures.get(c.id);
    if (!rec) return;
    rec.lastUse = presentFrame;
    syncStorageMirror(c.id | 0);
    if (c.id >= 61440) { reportError('table texture id ' + c.id + ' collides with sampler slots'); return; }
    const dim = c.dim || '2d';
    if (!rec.full) {
      let layers = 1;
      if (dim === 'cube') { if (rec.layers < 6) return; layers = 6; }
      const view = getView(c.id, 0, rec.mips, 0, layers, dim);
      if (!view) return;
      const ok = await tableSet(c.id, view, rec.tkey, 't');
      if (!ok) return;
      // A texture reused as a non-full texture may still have an old full-usage mirror bound in this slot.
      const oldM = mirrors.get(c.id);
      if (oldM) {
        mirrors.delete(c.id);
        try { oldM.tex.destroy(); } catch (_) {}
      }
      return;
    }
    // Full-usage textures can have RENDER_ATTACHMENT/STORAGE usage, which Dawn's resource table rejects
    // (Update requires TextureUsage::TextureBinding); expose a sample-only mirror and keep it in sync.
    const mkey = rec.mkey;
    let m = mirrors.get(c.id);
    let created = false, oldM = null;
    if (!m || m.key !== mkey) {
      oldM = m || null;
      const size = rec.dim === '3d' ? { width: rec.w, height: rec.h, depthOrArrayLayers: rec.d }
                                     : { width: rec.w, height: rec.h, depthOrArrayLayers: Math.max(1, rec.layers) };
      let texM;
      try {
        const descM = {
          label: 'nvn table mirror ' + c.id, size, format: rec.fmt, mipLevelCount: rec.mips, sampleCount: 1,
          dimension: rec.dim === '3d' ? '3d' : '2d', usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
        };
        if (/-srgb$/.test(rec.fmt) && !/^bc/.test(rec.fmt)) descM.viewFormats = [rec.fmt.replace(/-srgb$/, '')];
        texM = device.createTexture(descM);
      } catch (e) { reportError('mirror create ' + c.id + ' ' + rec.fmt + ': ' + e); return; }
      let v;
      const layerCount = dim === 'cube' ? 6 : 1;
      try {
        v = texM.createView({ dimension: dim, baseMipLevel: 0, mipLevelCount: rec.mips, baseArrayLayer: 0, arrayLayerCount: layerCount });
      } catch (e) { reportError('mirror view ' + c.id + ' dim=' + dim + ': ' + e); return; }
      m = { key: mkey, tex: texM, view: v, w: rec.w, h: rec.h,
            layers: Math.max(1, rec.dim === '3d' ? rec.d : rec.layers), mips: Math.max(1, rec.mips), fmt: rec.fmt, lastUse: presentFrame };
      mirrors.set(c.id, m);
      stats.mirrors++;
      created = true;
      const ok = await tableSet(c.id, m.view, rec.mslot, 't');
      if (!ok) { if (oldM) mirrors.set(c.id, oldM); else mirrors.delete(c.id); return; }
      if (oldM) { try { oldM.tex.destroy(); } catch (_) {} }
    } else {
      const ok = await tableSet(c.id, m.view, rec.mslot, 't');
      if (!ok) return;
    }
    // Defer the mirror copy until a resource-table draw/dispatch actually needs it: multiple render-target updates
    // between samples coalesce into one copy, and targets that are never sampled through the table are not copied at all.
    rec.lastUse = presentFrame;
    m.lastUse = presentFrame;
    m.cpCount = (m.cpCount || 0) + 1;
    if (created || c.cp) {
      if (created) m.mirroredUniform = null;
      m.dirty = true;
      dirtyMirrors.add(c.id);
    }
  }

  // Copy all dirty resource-table mirrors from their render-target textures. Runs before a draw/dispatch that uses the
  // resource table; clears are flushed first so the copies see up-to-date contents.
  function flushDirtyMirrors() {
    if (!dirtyMirrors.size) return;
    endComputePass(); // copies cannot be recorded inside an open compute pass
    if (pass) endPass();
    if (pendingClears.size) flushPendingClears();
    for (const id of Array.from(dirtyMirrors)) {
      dirtyMirrors.delete(id);
      const rec = textures.get(id);
      const m = mirrors.get(id);
      if (!rec || !m || !m.dirty) continue;
      m.dirty = false;
      if (!rec.tex || !m.tex) continue;
      m.lastUse = presentFrame;
      // A full clear to the same value the mirror already holds leaves the mirror identical: skip the copy.
      if (rec.uniform != null && rec.uniform === m.mirroredUniform) {
        const bppS = __nxFmtBpp(rec.fmt);
        const skip = rec.w * rec.h * Math.max(1, rec.layers) * bppS * (rec.mips > 1 ? 4 / 3 : 1);
        stats.mirrorSkipBytes = (stats.mirrorSkipBytes || 0) + skip;
        m.skipCount = (m.skipCount || 0) + 1;
        continue;
      }
      ensureEnc();
      try {
        const layers = Math.max(1, rec.layers), mips = Math.max(1, rec.mips);
        const bpp = __nxFmtBpp(rec.fmt);
        let copyBytes = 0;
        for (let mip = 0; mip < mips; mip++) {
          const mw = Math.max(1, rec.w >> mip), mh = Math.max(1, rec.h >> mip);
          if (rec.dim === '3d') {
            const md = Math.max(1, rec.d >> mip);
            enc.copyTextureToTexture({ texture: rec.tex, mipLevel: mip, origin: { x: 0, y: 0, z: 0 } },
              { texture: m.tex, mipLevel: mip, origin: { x: 0, y: 0, z: 0 } }, { width: mw, height: mh, depthOrArrayLayers: md });
            copyBytes += mw * mh * md * bpp;
          } else {
            for (let layer = 0; layer < layers; layer++)
              enc.copyTextureToTexture({ texture: rec.tex, mipLevel: mip, origin: { x: 0, y: 0, z: layer } },
                { texture: m.tex, mipLevel: mip, origin: { x: 0, y: 0, z: layer } }, { width: mw, height: mh, depthOrArrayLayers: 1 });
            copyBytes += mw * mh * layers * bpp;
          }
        }
        stats.mirrorCopyBytes = (stats.mirrorCopyBytes || 0) + copyBytes;
        stats.mirrorCopies = (stats.mirrorCopies || 0) + 1;
        m.copyBytes = (m.copyBytes || 0) + copyBytes;
        m.mirroredUniform = rec.uniform;
      } catch (e) { reportError('mirror copy ' + id + ': ' + e); }
    }
  }

  async function handleTableSmp(c) {
    if (!resourceTable) return;
    const smp = getSampler(c.smp || []);
    if (!smp) return;
    await tableSet(c.slot | 0, smp, 's:' + (c.smp || []).join('|'), 'sm');
  }

  // RGBA8 -> BC1 encoder for opaque ASTC textures decoded on the C++ side. One invocation per 4x4 block; port of the
  // runtime's bc1_encode.comp (principal-axis endpoints + two least-squares refinement passes, edge texels clamped).
  const BC1_ENCODE_WGSL = `
struct Params { width: u32, height: u32, stride: u32, _pad: u32 };
@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read> px: array<u32>;
@group(0) @binding(2) var<storage, read_write> outb: array<u32>;

struct AssignOut { err: f32, st: array<u32, 16> };

fn texel(x: u32, y: u32) -> vec3<f32> {
  let cx = min(x, P.width - 1u);
  let cy = min(y, P.height - 1u);
  let c = unpack4x8unorm(px[cy * P.width + cx]);
  return c.rgb * 255.0;
}
fn to565(c: vec3<f32>) -> u32 {
  let q = vec3<u32>(round(clamp(c, vec3<f32>(0.0), vec3<f32>(255.0)) * vec3<f32>(31.0, 63.0, 31.0) / 255.0));
  return (q.x << 11u) | (q.y << 5u) | q.z;
}
fn from565(v: u32) -> vec3<f32> {
  let q = vec3<u32>((v >> 11u) & 31u, (v >> 5u) & 63u, v & 31u);
  return vec3<f32>(f32((q.x << 3u) | (q.x >> 2u)), f32((q.y << 2u) | (q.y >> 4u)), f32((q.z << 3u) | (q.z >> 2u)));
}
fn assign(e0: vec3<f32>, e1: vec3<f32>, T: array<vec3<f32>, 16>) -> AssignOut {
  var o: AssignOut;
  let d = e1 - e0;
  let l2 = dot(d, d);
  let sc = select(0.0, 3.0 / l2, l2 > 0.0);
  var err = 0.0;
  for (var i = 0; i < 16; i++) {
    let s = clamp(round(dot(T[i] - e0, d) * sc), 0.0, 3.0);
    o.st[i] = u32(s);
    let e = T[i] - (e0 + d * (s / 3.0));
    err += dot(e, e);
  }
  o.err = err;
  return o;
}
@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
  let bx = (P.width + 3u) / 4u;
  let by = (P.height + 3u) / 4u;
  if (id.x >= bx || id.y >= by) { return; }
  var T: array<vec3<f32>, 16>;
  var mean = vec3<f32>(0.0);
  for (var i = 0u; i < 16u; i++) {
    T[i] = texel(id.x * 4u + (i & 3u), id.y * 4u + (i >> 2u));
    mean += T[i];
  }
  mean /= 16.0;
  var c0v = vec3<f32>(0.0); var c1v = vec3<f32>(0.0); var c2v = vec3<f32>(0.0);
  for (var i = 0; i < 16; i++) {
    let d = T[i] - mean;
    c0v += d * d.x; c1v += d * d.y; c2v += d * d.z;
  }
  let dg = vec3<f32>(c0v.x, c1v.y, c2v.z);
  let m = max(dg.x, max(dg.y, dg.z));
  var ax = vec3<f32>(0.0);
  if (m >= 1e-3) {
    ax = select(select(c2v, c1v, dg.y == m), c0v, dg.x == m);
    for (var k = 0; k < 4; k++) {
      let nx = c0v * ax.x + c1v * ax.y + c2v * ax.z;
      ax = nx * inverseSqrt(max(dot(nx, nx), 1e-30));
    }
  }
  var lo = 0.0; var hi = 0.0;
  for (var i = 0; i < 16; i++) {
    let p = dot(T[i] - mean, ax);
    lo = min(lo, p); hi = max(hi, p);
  }
  var c0 = to565(mean + ax * hi);
  var c1 = to565(mean + ax * lo);
  var ao = assign(from565(c0), from565(c1), T);
  var err = ao.err;
  var st = ao.st;
  for (var it = 0; it < 2 && err > 0.0; it++) {
    var aa = 0.0; var ab = 0.0; var bb = 0.0;
    var pa = vec3<f32>(0.0); var pb = vec3<f32>(0.0);
    for (var i = 0; i < 16; i++) {
      let w = f32(st[i]) / 3.0; let u = 1.0 - w;
      aa += u * u; ab += u * w; bb += w * w;
      pa += u * T[i]; pb += w * T[i];
    }
    let det = aa * bb - ab * ab;
    if (abs(det) < 1e-4) { break; }
    let n0 = to565((pa * bb - pb * ab) / det);
    let n1 = to565((pb * aa - pa * ab) / det);
    let nao = assign(from565(n0), from565(n1), T);
    if (nao.err >= err) { break; }
    err = nao.err; c0 = n0; c1 = n1; st = nao.st;
  }
  var idx = 0u;
  if (c0 != c1) {
    let swapped = c0 < c1;
    if (swapped) { let s = c0; c0 = c1; c1 = s; }
    for (var i = 0u; i < 16u; i++) {
      let s = select(st[i], 3u - st[i], swapped);
      let code = select(select(s + 1u, 1u, s == 3u), 0u, s == 0u);
      idx |= code << (2u * i);
    }
  }
  let base = id.y * P.stride + id.x * 2u;
  outb[base] = (c0 & 0xFFFFu) | ((c1 & 0xFFFFu) << 16u);
  outb[base + 1u] = idx;
}`;
  function getBc1Pipeline() {
    if (bc1Pipe) return bc1Pipe;
    try {
      const mod = device.createShaderModule({ label: 'nvn bc1 encode', code: BC1_ENCODE_WGSL });
      bc1BglLayout = device.createBindGroupLayout({ label: 'nvn bc1 encode bgl', entries: [
        { binding: 0, visibility: GPUShaderStage.COMPUTE, buffer: { type: 'uniform' } },
        { binding: 1, visibility: GPUShaderStage.COMPUTE, buffer: { type: 'read-only-storage' } },
        { binding: 2, visibility: GPUShaderStage.COMPUTE, buffer: { type: 'storage' } },
      ] });
      const layout = device.createPipelineLayout({ label: 'nvn bc1 encode layout', bindGroupLayouts: [bc1BglLayout] });
      bc1Pipe = device.createComputePipeline({ label: 'nvn bc1 encode pipe', layout, compute: { module: mod, entryPoint: 'main' } });
    } catch (e) { reportError('bc1 pipeline: ' + e); bc1Pipe = null; }
    return bc1Pipe;
  }
  // One persistent scratch pair for BC1 encode uploads.  Reusing it keeps at most one RGBA8 input + BC1 output
  // allocation in VRAM and preserves queue order between consecutive uploads (writeBuffer is ordered after earlier
  // submits), instead of creating/freeing a buffer per uploaded mip that all stay alive until the GPU drains.
  const bc1Scratch = { inBuf: null, inCap: 0, outBuf: null, outCap: 0, pBuf: null };
  function encodeBc1Upload(rec, c, data) {
    const pipe = getBc1Pipeline();
    if (!pipe) return false;
    const w = c.w | 0, h = c.h | 0;
    if (!(w > 0 && h > 0) || c.len !== w * h * 4) {
      reportError('bc1 upload bad size ' + c.id + ' mip ' + c.mip + ' ' + w + 'x' + h + ' len=' + c.len);
      return false;
    }
    const bx = (w + 3) >> 2, by = (h + 3) >> 2;
    const strideBytes = Math.ceil((bx * 8) / 256) * 256;
    const inSize = Math.max(16, c.len), outSize = Math.max(16, strideBytes * by);
    submitEnc();   // flush already-recorded commands so the upload keeps its place in the queue
    let inBuf = null, outBuf = null, pBuf = null;
    try {
      if (!bc1Scratch.inBuf || bc1Scratch.inCap < inSize) {
        const old = bc1Scratch.inBuf;
        const cap = Math.max(inSize, 1 << 20);
        inBuf = device.createBuffer({ label: 'nvn bc1 scratch in', size: cap, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
        bc1Scratch.inBuf = inBuf; bc1Scratch.inCap = cap;
        if (old) destroyTexLater(old);
      } else inBuf = bc1Scratch.inBuf;
      if (!bc1Scratch.outBuf || bc1Scratch.outCap < outSize) {
        const old = bc1Scratch.outBuf;
        const cap = Math.max(outSize, 256 << 10);
        outBuf = device.createBuffer({ label: 'nvn bc1 scratch out', size: cap, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
        bc1Scratch.outBuf = outBuf; bc1Scratch.outCap = cap;
        if (old) destroyTexLater(old);
      } else outBuf = bc1Scratch.outBuf;
      if (!bc1Scratch.pBuf) bc1Scratch.pBuf = device.createBuffer({ size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
      pBuf = bc1Scratch.pBuf;
      try { device.queue.writeBuffer(inBuf, 0, data); }
      catch (e) { device.queue.writeBuffer(inBuf, 0, data.slice()); }
      device.queue.writeBuffer(pBuf, 0, new Uint32Array([w, h, strideBytes >> 2, 0]));
      const bg = device.createBindGroup({ layout: bc1BglLayout, entries: [
        { binding: 0, resource: { buffer: pBuf } },
        { binding: 1, resource: { buffer: inBuf } },
        { binding: 2, resource: { buffer: outBuf } },
      ] });
      const e = device.createCommandEncoder({ label: 'nvn bc1 encode' });
      const cp = e.beginComputePass();
      cp.setPipeline(pipe); cp.setBindGroup(0, bg);
      cp.dispatchWorkgroups((bx + 7) >> 3, (by + 7) >> 3, 1);
      cp.end();
      e.copyBufferToTexture({ buffer: outBuf, offset: 0, bytesPerRow: strideBytes, rowsPerImage: by },
        { texture: rec.tex, mipLevel: c.mip | 0, origin: { x: 0, y: 0, z: 0 } },
        { width: bx * 4, height: by * 4, depthOrArrayLayers: 1 });
      device.queue.submit([e.finish()]);
      stats.bc1Encodes = (stats.bc1Encodes || 0) + 1;
      stats.bc1Bytes = (stats.bc1Bytes || 0) + bx * by * 8;
      stats.bc1ScratchMB = +(((bc1Scratch.inCap || 0) + (bc1Scratch.outCap || 0)) / 1048576).toFixed(1);
      return true;
    } catch (e) {
      reportError('bc1 encode ' + c.id + ' mip ' + c.mip + ': ' + e);
      return false;
    }
  }

  function handleUpload(c, bin) {
    const rec = textures.get(c.id);
    if (!rec) { reportError('upload to missing texture ' + c.id); return; }
    rec.lastUse = presentFrame;
    if (!ensureTex(rec)) return;
    flushPendingClears(c.id);
    if (c.off + c.len > bin.byteLength) { reportError('upload out of bounds for texture ' + c.id); return; }
    const raw = binU8(bin, c.off, c.len);
    if (c.bc1 && /^bc1-/.test(rec.fmt)) {
      if (encodeBc1Upload(rec, c, raw)) {
        rec.uniform = null;
        stats.uploads++;
        stats.uploadBytes += c.len;
        if ((stats.bc1Encodes || 0) <= 4) log('C2 PRESENTER: bc1 encode tex ' + c.id + ' mip ' + c.mip + ' ' + c.w + 'x' + c.h + ' bytes=' + c.len);
      }
      return;
    }
    const data = raw.slice();
    const depthOrArrayLayers = Math.max(1, c.d * c.layers);
    const layout = { offset: 0, bytesPerRow: c.bpr, rowsPerImage: c.rpi };
    let cw = c.w, ch = c.h;
    if (BLOCK_COMPRESSED.test(rec.fmt)) {
      const lw = Math.max(1, rec.w >> (c.mip | 0)), lh = Math.max(1, rec.h >> (c.mip | 0));
      cw = Math.min(lw, Math.ceil(cw / 4) * 4); ch = Math.min(lh, Math.ceil(ch / 4) * 4);
    }
    try {
      device.queue.writeTexture(
        { texture: rec.tex, mipLevel: c.mip, origin: { x: 0, y: 0, z: 0 } }, data, layout,
        { width: cw, height: ch, depthOrArrayLayers });
      rec.uniform = null;
      stats.uploads++;
      stats.uploadBytes += c.len;
      if (stats.uploads <= 4) log('C2 PRESENTER: upload tex ' + c.id + ' mip ' + c.mip + ' ' + c.w + 'x' + c.h + ' layers=' + c.layers + ' d=' + c.d + ' fmt=' + rec.fmt + ' bytes=' + c.len + ' bpr=' + c.bpr + ' rpi=' + c.rpi);
    } catch (e) {
      reportError('writeTexture ' + c.id + ' mip ' + c.mip + ': ' + e);
    }
  }

  function handleWriteTex(c, bin) {
    const rec = textures.get(c.id);
    if (!rec) { reportError('writetex missing texture ' + c.id); return; }
    rec.lastUse = presentFrame;
    if (!ensureTex(rec)) return;
    if (c.off + c.len > bin.byteLength) { reportError('writetex out of bounds tex ' + c.id); return; }
    const key = vkey(c.id, c.mip, 1, c.z, 1, '2d');
    if (pass && passViewKeys.has(key)) { endPass(); submitEnc(); }
    const data = binU8(bin, c.off, c.len).slice();
    try {
      device.queue.writeTexture(
        { texture: rec.tex, mipLevel: c.mip, origin: { x: c.x | 0, y: c.y | 0, z: c.z | 0 } }, data,
        { offset: 0, bytesPerRow: c.bpr, rowsPerImage: c.rpi },
        { width: c.w, height: c.h, depthOrArrayLayers: c.layers });
      rec.uniform = null;
      stats.writetex = (stats.writetex || 0) + 1;
      if (!stats.writetexLogged) { stats.writetexLogged = true; log('C2 PRESENTER: writetex first tex ' + c.id + ' mip ' + c.mip + ' origin ' + c.x + ',' + c.y + ',' + c.z + ' ' + c.w + 'x' + c.h + ' bpr=' + c.bpr + ' rpi=' + c.rpi + ' bytes=' + c.len); }
    } catch (e) {
      stats.writetexErr = (stats.writetexErr || 0) + 1;
      if (stats.writetexErr <= 4) reportError('writeTexture(region) ' + c.id + ': ' + e);
    }
  }

  function handleCopyTex(c) {
    const srec = textures.get(c.src), drec = textures.get(c.dst);
    if (!srec || !drec) return;
    srec.lastUse = presentFrame; drec.lastUse = presentFrame;
    srec.usedCopySrc = (srec.usedCopySrc || 0) + 1; drec.usedCopyDst = (drec.usedCopyDst || 0) + 1;
    drec.uniform = null;
    if (!ensureTex(srec) || !ensureTex(drec)) return;
    flushPendingClears(c.src);
    flushPendingClears(c.dst);
    if (pass) endPass();
    endComputePass();
    ensureEnc();
    try {
      const s3d = srec.dim === '3d', d3d = drec.dim === '3d';
      const layers = d3d ? Math.max(1, c.d | 0) : Math.max(1, c.layers | 0);
      const so = { x: c.sx, y: c.sy, z: s3d ? c.sz : (srec.layers > 1 ? c.slayer : 0) };
      const dorig = { x: c.dx, y: c.dy, z: d3d ? c.dz : (drec.layers > 1 ? c.dlayer : 0) };
      enc.copyTextureToTexture({ texture: srec.tex, mipLevel: c.smip, origin: so }, { texture: drec.tex, mipLevel: c.dmip, origin: dorig },
        { width: c.w, height: c.h, depthOrArrayLayers: layers });
      stats.copies = (stats.copies || 0) + 1;
      if (nxDebug.trace) { stats.traceBuf = stats.traceBuf || []; stats.traceBuf.push('cp' + c.src + '>' + c.dst); }
      if (!stats.copySeen) stats.copySeen = new Set();
      const ck = c.src + '->' + c.dst + ' ' + c.w + 'x' + c.h + ' mip' + c.smip + '->' + c.dmip;
      if (!stats.copySeen.has(ck) && stats.copySeen.size < 30) { stats.copySeen.add(ck); log('C2 PRESENTER: copytex ' + ck); }
    } catch (e) {
      stats.copyErr = (stats.copyErr || 0) + 1;
      if (stats.copyErr <= 4) reportError('copyTextureToTexture ' + c.src + '->' + c.dst + ': ' + e);
    }
  }

  function handleCopyTexRs(c) {
    const srec = textures.get(c.src), drec = textures.get(c.dst);
    if (!srec || !drec) { reportError('copytexrs missing texture ' + c.src + '->' + c.dst); return; }
    srec.lastUse = presentFrame; drec.lastUse = presentFrame;
    drec.uniform = null;
    if (pass) endPass();
    endComputePass();
    ensureEnc();
    const sampler = getSampler(c.linear ? ['linear', 'linear', 'nearest', 'clamp-to-edge', 'clamp-to-edge', 'clamp-to-edge', 0, 32, 1, 'none']
                                        : ['nearest', 'nearest', 'nearest', 'clamp-to-edge', 'clamp-to-edge', 'clamp-to-edge', 0, 32, 1, 'none']);
    const layers = Math.max(1, c.layers | 0);
    const smw = Math.max(1, srec.w >> (c.smip | 0)), smh = Math.max(1, srec.h >> (c.smip | 0));
    let u0 = c.sx / smw, v0 = c.sy / smh, u1 = (c.sx + c.sw) / smw, v1 = (c.sy + c.sh) / smh;
    if (c.mx) { const t = u0; u0 = u1; u1 = t; }
    if (c.my) { const t = v0; v0 = v1; v1 = t; }
    const rectBuf = makeBuffer(new Float32Array([u0, v0, u1, v1]), GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST, 16);
    const depthSrc = !!c.sdepth || /^depth/.test(srec.fmt || '');
    const depthDst = /^depth/.test(drec.fmt || '');
    for (let layer = 0; layer < layers; layer++) {
      const sv = getView(c.src, c.smip, 1, (c.slayer | 0) + layer, 1, '2d');
      const dv = depthSrc && depthDst ? getDepthMirrorView(c.dst, c.dmip, 1, (c.dlayer | 0) + layer, 1, '2d', true)
                                      : getView(c.dst, c.dmip, 1, (c.dlayer | 0) + layer, 1, '2d');
      if (!sv || !dv) { reportError('copytexrs views ' + c.src + '->' + c.dst); continue; }
      let pipe, entries;
      if (depthSrc) {
        pipe = getDepthCopyPipeline(depthDst ? 'r32float' : drec.fmt, !!c.linear);
        if (!pipe) continue;
        entries = [{ binding: 0, resource: sv }, { binding: 1, resource: { buffer: rectBuf } }];
      } else {
        pipe = getCopyBlitPipeline(drec.fmt);
        if (!pipe) continue;
        entries = [{ binding: 0, resource: sv }, { binding: 1, resource: sampler }, { binding: 2, resource: { buffer: rectBuf } }];
      }
      try {
        const bg = device.createBindGroup({ layout: pipe.getBindGroupLayout(0), entries });
        const rp = enc.beginRenderPass({ colorAttachments: [{ view: dv, loadOp: 'load', storeOp: 'store' }] });
        rp.setViewport(c.dx, c.dy, c.dw, c.dh, 0, 1);
        rp.setScissorRect(c.dx, c.dy, c.dw, c.dh);
        rp.setPipeline(pipe); rp.setBindGroup(0, bg); rp.draw(3, 1, 0, 0); rp.end();
      } catch (e) { reportError('copytexrs pass ' + c.src + '->' + c.dst + ': ' + e); }
    }
    stats.copyResize = (stats.copyResize || 0) + 1;
    if (nxDebug.trace) { stats.traceBuf = stats.traceBuf || []; stats.traceBuf.push('cp' + c.src + '>' + c.dst + (c.linear ? 'L' : 'N')); }
    const ck = 'rs ' + c.src + '->' + c.dst + ' ' + c.sw + 'x' + c.sh + '->' + c.dw + 'x' + c.dh + ' sdepth=' + depthSrc + ' lin=' + !!c.linear + ' dstfmt=' + drec.fmt;
    if (!stats.copyRsSeen) stats.copyRsSeen = new Set();
    if (!stats.copyRsSeen.has(ck) && stats.copyRsSeen.size < 16) { stats.copyRsSeen.add(ck); log('C2 PRESENTER: copytexrs ' + ck); }
  }

  // NVN nvnCommandBufferDownsample: resolve/downsample a source texture into the destination (box-filtered when the
  // dimensions differ).  Used by the game for small reduced-resolution targets (e.g. the 16x16 auto-exposure source);
  // without it those render targets stay zero and auto-exposure pins to its darkest value.
  function handleDownsample(c) {
    const srec = textures.get(c.src), drec = textures.get(c.dst);
    if (!srec || !drec) { reportError('downsample missing texture ' + c.src + '->' + c.dst); return; }
    srec.lastUse = presentFrame; drec.lastUse = presentFrame;
    drec.uniform = null;
    const smip = c.smip | 0, dmip = c.dmip | 0;
    const smw = Math.max(1, srec.w >> smip), smh = Math.max(1, srec.h >> smip);
    const dw = Math.max(1, drec.w >> dmip), dh = Math.max(1, drec.h >> dmip);
    const slayer = c.slayer | 0, dlayer = c.dlayer | 0;
    const layers = Math.max(1, Math.min(srec.dim === '3d' ? 1 : (srec.layers || 1), drec.dim === '3d' ? 1 : (drec.layers || 1)));
    const depthSrc = /^depth/.test(srec.fmt || ''), depthDst = /^depth/.test(drec.fmt || '');
    const boxFmt = !depthSrc && !depthDst && !/uint|sint/.test(drec.fmt || '') && smw >= dw && smh >= dh;
    const boxPipe = boxFmt ? getBoxDownsamplePipeline(drec.fmt) : null;
    if (!boxPipe) {
      // Fallback: bilinear/nearest scaled blit via the copy-resize path.
      handleCopyTexRs({ src: c.src, dst: c.dst, smip, dmip, slayer, dlayer, sx: 0, sy: 0, sw: smw, sh: smh,
        dx: 0, dy: 0, dw, dh, layers, linear: 1, mx: 0, my: 0 });
      stats.downsamples = (stats.downsamples || 0) + 1;
      return;
    }
    flushPendingClears(c.src);
    flushPendingClears(c.dst);
    if (pass) endPass();
    endComputePass();
    ensureEnc();
    const dimsBuf = makeBuffer(new Uint32Array([smw, smh, dw, dh]), GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST, 16);
    let done = 0;
    for (let layer = 0; layer < layers; layer++) {
      const sv = getView(c.src, smip, 1, slayer + layer, 1, '2d');
      const dv = getView(c.dst, dmip, 1, dlayer + layer, 1, '2d');
      if (!sv || !dv) { reportError('downsample views ' + c.src + '->' + c.dst); break; }
      try {
        const bg = device.createBindGroup({ layout: boxPipe.getBindGroupLayout(0),
          entries: [{ binding: 0, resource: sv }, { binding: 1, resource: { buffer: dimsBuf } }] });
        const rp = enc.beginRenderPass({ colorAttachments: [{ view: dv, loadOp: 'clear', storeOp: 'store', clearValue: { r: 0, g: 0, b: 0, a: 0 } }] });
        rp.setPipeline(boxPipe);
        rp.setBindGroup(0, bg);
        rp.draw(3, 1, 0, 0);
        rp.end();
        done++;
      } catch (e) {
        stats.downsampleErr = (stats.downsampleErr || 0) + 1;
        if (stats.downsampleErr <= 4) reportError('downsample pass ' + c.src + '->' + c.dst + ': ' + e);
        break;
      }
    }
    stats.downsamples = (stats.downsamples || 0) + (done ? 1 : 0);
    if (nxDebug.trace) { stats.traceBuf = stats.traceBuf || []; stats.traceBuf.push('ds' + c.src + '>' + c.dst); }
    const ck = 'ds ' + c.src + '->' + c.dst + ' ' + smw + 'x' + smh + '->' + dw + 'x' + dh + ' mip' + smip + '->' + dmip + ' layers=' + layers + ' fmt=' + drec.fmt;
    if (!stats.downsampleSeen) stats.downsampleSeen = new Set();
    if (!stats.downsampleSeen.has(ck) && stats.downsampleSeen.size < 12) { stats.downsampleSeen.add(ck); log('C2 PRESENTER: downsample ' + ck); }
  }

  // DLSS evaluation fallback: upsample the requested input colour region into the output region (bilinear blit).  The
  // native backend runs a temporal upscaler here; for the web backend the important part is producing the output image
  // in the same pass order (the renderer's later passes consume it).
  function runTaau(c, srec, drec, smip, smw, smh, dmip) {
    const cw = c.sw | 0, ch = c.sh | 0, ow = c.dw | 0, oh = c.dh | 0;
    if (!(cw > 0 && ch > 0 && ow > 0 && oh > 0)) return false;
    const pipe = getCopyBlitPipeline(drec.fmt);
    const colorView = getView(c.src, smip, 1, c.slayer | 0, 1, '2d');
    const outView = getView(c.dst, dmip, 1, c.dlayer | 0, 1, '2d');
    if (!pipe || !colorView || !outView) return false;
    const nf = c.nf | 0, mvLow = (nf & 2) !== 0;
    // depth input
    let depView = null, depBase = [c.sx | 0, c.sy | 0], depRatio = [1, 1];
    if (c.did !== undefined) {
      const rec = textures.get(c.did | 0);
      if (rec) {
        const mip = c.dm | 0, lay = c.dl | 0;
        const isDepth = /^depth/.test(rec.fmt || '');
        const v = isDepth ? getDepthMirrorView(c.did | 0, mip, 1, lay, 1, '2d', true) : getView(c.did | 0, mip, 1, lay, 1, '2d');
        if (v) {
          depView = v;
          const iw = Math.max(1, rec.w >> mip), ih = Math.max(1, rec.h >> mip);
          const bx = Math.floor(c.dbx || 0), by = Math.floor(c.dby || 0);
          depBase = [bx, by];
          depRatio = [Math.max(0, Math.min(c.dbw | 0, iw - bx) / Math.max(1, cw)),
                      Math.max(0, Math.min(c.dbh | 0, ih - by) / Math.max(1, ch))];
        }
      }
    }
    if (!depView) { depView = colorView; depBase = [c.sx | 0, c.sy | 0]; depRatio = [1, 1]; }
    // motion input
    let motView = taauZeroView, motBase = [0, 0], motRatio = [0, 0], motScale = [0, 0];
    const mvPerW = mvLow ? cw : ow, mvPerH = mvLow ? ch : oh;
    if (c.mid !== undefined) {
      const rec = textures.get(c.mid | 0);
      if (rec) {
        const mip = c.mm | 0, lay = c.ml | 0;
        const v = getView(c.mid | 0, mip, 1, lay, 1, '2d');
        if (v) {
          motView = v;
          const iw = Math.max(1, rec.w >> mip), ih = Math.max(1, rec.h >> mip);
          const bx = Math.floor(c.mbx || 0), by = Math.floor(c.mby || 0);
          motBase = [bx, by];
          motRatio = [Math.max(0, Math.min(c.mbw | 0, iw - bx) / Math.max(1, mvPerW)),
                      Math.max(0, Math.min(c.mbh | 0, ih - by) / Math.max(1, mvPerH))];
          motScale = [(c.mvsx || 0) / Math.max(1, mvPerW), (c.mvsy || 0) / Math.max(1, mvPerH)];
        }
      }
    }
    // bias mask input
    let maskView = taauZeroView, maskBase = [0, 0], maskRatio = [0, 0], hasMask = false;
    if (c.kid !== undefined) {
      const rec = textures.get(c.kid | 0);
      if (rec) {
        const mip = c.km | 0, lay = c.kl | 0;
        const v = getView(c.kid | 0, mip, 1, lay, 1, '2d');
        if (v) {
          hasMask = true; maskView = v;
          const iw = Math.max(1, rec.w >> mip), ih = Math.max(1, rec.h >> mip);
          const bx = Math.floor(c.kbx || 0), by = Math.floor(c.kby || 0);
          maskBase = [bx, by];
          maskRatio = [Math.max(0, Math.min(c.kbw | 0, iw - bx) / Math.max(1, cw)),
                       Math.max(0, Math.min(c.kbh | 0, ih - by) / Math.max(1, ch))];
        }
      }
    }
    // history ping-pong
    const net = c.net | 0;
    let st = taauHist.get(net);
    if (!st || st.w !== ow || st.h !== oh) {
      if (st) { for (const t of st.texs) destroyTexLater(t); }
      const texs = [], views = [];
      for (let i = 0; i < 2; i++) {
        const t = device.createTexture({ label: 'nvn taau history ' + i, size: { width: ow, height: oh, depthOrArrayLayers: 1 },
          format: 'rgba16float', mipLevelCount: 1, sampleCount: 1, dimension: '2d',
          usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.COPY_SRC });
        texs.push(t);
        views.push(t.createView({ dimension: '2d', baseMipLevel: 0, mipLevelCount: 1, baseArrayLayer: 0, arrayLayerCount: 1 }));
      }
      st = { w: ow, h: oh, texs, views, cur: 0, valid: false, prevJ: [0, 0] };
      taauHist.set(net, st);
    }
    const reset = !!c.reset || !st.valid;
    const jx = c.jx || 0, jy = c.jy || 0;
    let mvOff = [0, 0];
    if ((nf & 4) !== 0 && st.valid) mvOff = [(jx - st.prevJ[0]) / Math.max(1, cw), (jy - st.prevJ[1]) / Math.max(1, ch)];
    const u32 = new Uint32Array(28), f32 = new Float32Array(u32.buffer);
    f32[0] = cw; f32[1] = ch; f32[2] = c.sx | 0; f32[3] = c.sy | 0; f32[4] = ow; f32[5] = oh; f32[6] = jx; f32[7] = jy;
    f32[8] = motScale[0]; f32[9] = motScale[1]; f32[10] = mvOff[0]; f32[11] = mvOff[1];
    f32[12] = depBase[0]; f32[13] = depBase[1]; f32[14] = depRatio[0]; f32[15] = depRatio[1];
    f32[16] = motBase[0]; f32[17] = motBase[1]; f32[18] = motRatio[0]; f32[19] = motRatio[1];
    f32[20] = maskBase[0]; f32[21] = maskBase[1]; f32[22] = maskRatio[0]; f32[23] = maskRatio[1];
    u32[24] = (reset ? 1 : 0) | ((nf & 8) ? 2 : 0) | (!mvLow ? 4 : 0) | (hasMask ? 8 : 0);
    f32[25] = 12.0;
    device.queue.writeBuffer(taauUniform, 0, u32);
    const srcIdx = st.cur, dstIdx = st.cur ^ 1;
    let bg;
    try {
      bg = device.createBindGroup({ layout: taauBgl, entries: [
        { binding: 0, resource: { buffer: taauUniform } },
        { binding: 1, resource: colorView },
        { binding: 2, resource: st.views[srcIdx] },
        { binding: 3, resource: taauSampler },
        { binding: 4, resource: depView },
        { binding: 5, resource: motView },
        { binding: 6, resource: maskView },
        { binding: 7, resource: st.views[dstIdx] },
      ] });
    } catch (e) { throw new Error('taau bind group: ' + e); }
    const cp = enc.beginComputePass();
    cp.setPipeline(taauPipe);
    cp.setBindGroup(0, bg);
    cp.dispatchWorkgroups(Math.ceil(ow / 8), Math.ceil(oh / 8), 1);
    cp.end();
    device.queue.writeBuffer(blitRectBuf, 0, new Float32Array([0, 0, 1, 1]));
    const outBg = device.createBindGroup({ layout: pipe.getBindGroupLayout(0), entries: [
      { binding: 0, resource: st.views[dstIdx] }, { binding: 1, resource: blitSampler }, { binding: 2, resource: { buffer: blitRectBuf } }] });
    const rp = enc.beginRenderPass({ colorAttachments: [{ view: outView, loadOp: 'load', storeOp: 'store' }] });
    rp.setViewport(c.dx, c.dy, c.dw, c.dh, 0, 1);
    rp.setScissorRect(c.dx, c.dy, c.dw, c.dh);
    rp.setPipeline(pipe); rp.setBindGroup(0, outBg); rp.draw(3, 1, 0, 0); rp.end();
    st.cur = dstIdx; st.valid = true; st.prevJ = [jx, jy];
    stats.taau = (stats.taau || 0) + 1;
    return true;
  }

  function handleDlss(c) {
    const srec = textures.get(c.src), drec = textures.get(c.dst);
    if (!srec || !drec) { reportError('dlss missing texture ' + c.src + '->' + c.dst); return; }
    srec.lastUse = presentFrame; drec.lastUse = presentFrame;
    drec.uniform = null;
    flushPendingClears(c.src);
    flushPendingClears(c.dst);
    if (pass) endPass();
    endComputePass();
    ensureEnc();
    const smip = c.smip | 0, dmip = c.dmip | 0;
    const smw = Math.max(1, srec.w >> smip), smh = Math.max(1, srec.h >> smip);
    let done = false;
    if (taauPipe && taauBgl && !nxDebug.noTaau) {
      try { done = runTaau(c, srec, drec, smip, smw, smh, dmip); }
      catch (e) {
        stats.taauErr = (stats.taauErr || 0) + 1;
        if (stats.taauErr <= 4) reportError('taau pass ' + c.src + '->' + c.dst + ': ' + e);
        done = false;
      }
    }
    if (done) {
      stats.dlss = (stats.dlss || 0) + 1;
      if (nxDebug.trace) { stats.traceBuf = stats.traceBuf || []; stats.traceBuf.push('dlss' + c.src + '>' + c.dst); }
      if (!stats.taauSeen) stats.taauSeen = new Set();
      const ck = c.src + '->' + c.dst + ' ' + c.sw + 'x' + c.sh + '->' + c.dw + 'x' + c.dh + ' mip' + smip + '->' + dmip + ' dstfmt=' + drec.fmt;
      if (!stats.taauSeen.has(ck) && stats.taauSeen.size < 8) { stats.taauSeen.add(ck); log('C2 PRESENTER: taau ' + ck + ' nf=' + (c.nf | 0) + ' mv=' + (c.mid !== undefined) + ' dp=' + (c.did !== undefined) + ' mk=' + (c.kid !== undefined)); }
      return;
    }
    // Fallback: bilinear upscale with jitter-compensated sampling positions.
    const jxo = (c.jx || 0) / smw, jyo = (c.jy || 0) / smh;
    const u0 = c.sx / smw + jxo, v0 = c.sy / smh + jyo, u1 = (c.sx + c.sw) / smw + jxo, v1 = (c.sy + c.sh) / smh + jyo;
    const rectBuf = makeBuffer(new Float32Array([u0, v0, u1, v1]), GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST, 16);
    const sampler = getSampler(['linear', 'linear', 'nearest', 'clamp-to-edge', 'clamp-to-edge', 'clamp-to-edge', 0, 32, 1, 'none']);
    const pipe = getCopyBlitPipeline(drec.fmt);
    const sv = getView(c.src, smip, 1, c.slayer | 0, 1, '2d');
    const dv = getView(c.dst, dmip, 1, c.dlayer | 0, 1, '2d');
    if (!pipe || !sv || !dv) { reportError('dlss setup ' + c.src + '->' + c.dst + ' fmt=' + drec.fmt); return; }
    try {
      const bg = device.createBindGroup({ layout: pipe.getBindGroupLayout(0),
        entries: [{ binding: 0, resource: sv }, { binding: 1, resource: sampler }, { binding: 2, resource: { buffer: rectBuf } }] });
      const rp = enc.beginRenderPass({ colorAttachments: [{ view: dv, loadOp: 'load', storeOp: 'store' }] });
      rp.setViewport(c.dx, c.dy, c.dw, c.dh, 0, 1);
      rp.setScissorRect(c.dx, c.dy, c.dw, c.dh);
      rp.setPipeline(pipe); rp.setBindGroup(0, bg); rp.draw(3, 1, 0, 0); rp.end();
      stats.dlss = (stats.dlss || 0) + 1;
      if (nxDebug.trace) { stats.traceBuf = stats.traceBuf || []; stats.traceBuf.push('dlss' + c.src + '>' + c.dst); }
      const ck = c.src + '->' + c.dst + ' ' + c.sw + 'x' + c.sh + '->' + c.dw + 'x' + c.dh + ' mip' + smip + '->' + dmip + ' dstfmt=' + drec.fmt;
      if (!stats.dlssSeen) stats.dlssSeen = new Set();
      if (!stats.dlssSeen.has(ck) && stats.dlssSeen.size < 12) { stats.dlssSeen.add(ck); log('C2 PRESENTER: dlss ' + ck); }
    } catch (e) {
      stats.dlssErr = (stats.dlssErr || 0) + 1;
      if (stats.dlssErr <= 4) reportError('dlss pass ' + c.src + '->' + c.dst + ': ' + e);
    }
  }

  function handleColClear(c) {
    { const r0 = textures.get(c.id); if (r0) r0.usedColClear = (r0.usedColClear || 0) + 1; }
    if (nxDebug.trace) { stats.traceBuf = stats.traceBuf || []; stats.traceBuf.push('clr' + c.id + 'm' + (c.mip|0) + 'l' + (c.layer|0)); }
    const layers = Math.max(1, c.layers | 0);
    for (let i = 0; i < layers; i++) {
      const key = vkey(c.id, c.mip, 1, c.layer + i, 1, '2d');
      if (pass && passViewKeys.has(key)) { endPass(); submitEnc(); }
      pendingClears.set(key, { kind: 'c', r: c.r, g: c.g, b: c.b, a: c.a });
    }
  }
  function handleDepthClear(c) {
    { const r0 = textures.get(c.id); if (r0) r0.usedDepthClear = (r0.usedDepthClear || 0) + 1; }
    const key = vkey(c.id, c.mip, 1, c.layer, 1, '2d');
    if (pass && passViewKeys.has(key)) { endPass(); submitEnc(); }
    pendingClears.set(key, { kind: 'd', depth: c.depth, stencil: c.stencil, hd: !!c.hd, hs: !!c.hs });
  }

  function makeBuffer(data, usage, size) {
    const sz = Math.max(16, size);
    const buf = device.createBuffer({ size: sz, usage });
    stats.bufNew++;
    encBuffers.push(buf);
    transientBufs.add(buf);
    if (data && data.length) device.queue.writeBuffer(buf, 0, data);
    return buf;
  }

  function arenaRound(n, a) { return Math.ceil(n / a) * a; }
  // Pack only the unique vertex/index byte ranges actually referenced by this batch into the blob ring. The rest of
  // the batch binary (uniform/storage slices and texture uploads) is never copied into GPU vertex/index buffers.
  let pendingBlobRecs = null;
  let blobCpuBuf = null;
  function prepareBlobBuffer(cmds, bin) {
    curBlobRec = null;
    pendingBlobRecs = null;
    if (!bin || !bin.byteLength) return;
    const list = [];
    const seen = new Set();
    let total = 0;
    const addSlice = (off, len, isIb) => {
      if (!(len > 0) || off < 0 || off + len > bin.byteLength) return;
      const ck = (off * 67108864 + len) * 2 + (isIb ? 1 : 0);
      if (seen.has(ck)) return;
      seen.add(ck);
      const padLen = arenaRound(len, 4);
      list.push({ ck, off, len, dst: total });
      total += padLen;
    };
    for (const c of cmds) {
      if (c.op !== 'draw') continue;
      for (const vb of (c.vb || [])) addSlice(vb.off, vb.len, false);
      if (c.ib) addSlice(c.ib.off, c.ib.len, true);
    }
    if (!list.length || total <= 0) return;
    const slot = curArenaSlot;
    let rec = blobRing[slot];
    const shrink = rec && rec.cap > total * 1.6 + (4 << 20);
    if (!rec || rec.cap < total || shrink) {
      const cap = Math.max(4 << 20, arenaRound(total + (2 << 20), 1 << 20));
      try {
        const buf = device.createBuffer({ label: 'nvn batch blob ' + cap, size: cap, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.VERTEX | GPUBufferUsage.INDEX });
        if (rec) { try { rec.buf.destroy(); } catch (_) {} }
        rec = blobRing[slot] = { buf, cap };
        stats.blobGrows = (stats.blobGrows || 0) + 1;
      } catch (e) { reportError('blob buffer ' + cap + ': ' + e); blobRing[slot] = null; return; }
    }
    try {
      // total is a multiple of 4; zero padding between/after slices stands in for alignment (vertex buffers are read at
      // their attribute stride, so the tail padding is never sampled). Reuse one CPU staging array across frames instead
      // of allocating (and zero-filling) a fresh multi-megabyte Uint8Array for every batch; only the 0-3 alignment pad
      // bytes between slices are explicitly zeroed. queue.writeBuffer copies the bytes synchronously.
      if (!blobCpuBuf || blobCpuBuf.length < total) blobCpuBuf = new Uint8Array(Math.max(total, 8 << 20));
      const cpu = blobCpuBuf.subarray(0, total);
      for (const it of list) {
        cpu.set(binU8(bin, it.off, it.len), it.dst);
        const padEnd = arenaRound(it.len, 4);
        if (padEnd > it.len) cpu.fill(0, it.dst + it.len, it.dst + padEnd);
      }
      device.queue.writeBuffer(rec.buf, 0, cpu);
      const recs = new Array(list.length);
      for (let i = 0; i < list.length; i++) {
        const it = list[i];
        recs[i] = [it.ck, { buf: rec.buf, off: it.dst, size: it.len, fromBlob: true }];
      }
      pendingBlobRecs = recs;
      curBlobRec = rec;
      stats.blobUpBytes = (stats.blobUpBytes || 0) + total;
    } catch (e) { reportError('blob write: ' + e); curBlobRec = null; pendingBlobRecs = null; }
  }

  function arenaEstimate(cmds) {
    let need = 0, needVb = 0;
    const pad = (x) => arenaRound(x, 256);
    for (const c of cmds) {
      if (c.op !== 'draw' && c.op !== 'dispatch') continue;
      for (const b of (c.binds || [])) {
        if (!b || b.z || b.sup || b.addr !== undefined || b.id !== undefined || b.sm !== undefined) continue;
        if (b.off === undefined || !(b.len > 0)) continue;
        const len = Math.min(b.len, 64 * 1024 * 1024);
        need += pad(b.sread ? 65536 : len + 256);
      }
      if (c.op === 'draw') {
        if (!curBlobRec) {
          for (const vb of (c.vb || [])) needVb += pad(vb.len + 256);
          if (c.ib) needVb += pad(c.ib.len + 256);
        }
      }
    }
    return { main: need, vb: needVb };
  }
  function arenaReset(cmds, bin) {
    const est = arenaEstimate(cmds);
    arenaDedupe.clear();
    uniformDedupe.clear();
    for (const a of arenaCur) { a.used = 0; a.uploaded = 0; }
    if (!arenaEnabled) return;
    for (let ai = 0; ai < arenaCur.length; ai++) {
      const a = arenaCur[ai];
      const want = (ai === ARENA_VB ? est.vb : est.main) + 65536;
      if (want <= a.cap) {
        // Shrink a slot that grew for an unusually large batch and is now mostly unused (quadratic hysteresis avoids
        // reallocating on normal frame-to-frame swings).
        const target = Math.max(4 << 20, arenaRound(want + (4 << 20), 1 << 20));
        if (a.cap > (8 << 20) && a.cap > target * 2) {
          let sb = null;
          try { sb = device.createBuffer({ label: 'nvn batch arena ' + a.name + ' ' + (target >> 20) + 'MB', size: target, usage: a.usage }); }
          catch (e) { sb = null; }
          if (sb) {
            if (a.buf) encBuffers.push(a.buf);
            a.buf = sb; a.cap = target; a.cpu = new Uint8Array(target);
            stats.arenaShrinks = (stats.arenaShrinks || 0) + 1;
            clearBgCache('arena shrink');
          }
        }
        continue;
      }
      const cap = Math.max(4 << 20, arenaRound(want, 1 << 20));
      let nb;
      try {
        nb = device.createBuffer({ label: 'nvn batch arena ' + a.name + ' ' + (cap >> 20) + 'MB', size: cap, usage: a.usage });
      } catch (e) { reportError('arena buffer ' + a.name + ' ' + cap + ': ' + e); arenaEnabled = false; return; }
      if (a.buf) encBuffers.push(a.buf);
      a.buf = nb; a.cap = cap; a.cpu = new Uint8Array(cap);
      stats.arenaGrows = (stats.arenaGrows || 0) + 1;
      clearBgCache('arena grow');
    }
  }
  function arenaAlloc(ai, data, len, reserve, tail) {
    const a = arenaCur[ai];
    if (!arenaEnabled || !a.buf || !a.cpu) return -1;
    const off = arenaRound(a.used, 256);
    if (off + Math.max(reserve, tail || 0) > a.cap) return -1;
    const n = Math.min(len, reserve);
    if (n > 0 && data && data.length) a.cpu.set(data.length > n ? data.subarray(0, n) : data, off);
    if (reserve > n) a.cpu.fill(0, off + n, off + reserve);
    a.used = off + reserve;
    return off;
  }
  function arenaUploadPending() {
    for (const a of arenaCur) {
      if (!arenaEnabled || !a.buf || !a.cpu || a.uploaded >= a.used) continue;
      try {
        device.queue.writeBuffer(a.buf, a.uploaded, a.cpu, a.uploaded, a.used - a.uploaded);
        stats.arenaUpBytes = (stats.arenaUpBytes || 0) + (a.used - a.uploaded);
      } catch (e) { reportError('arena upload ' + a.name + ': ' + e); }
      a.uploaded = a.used;
    }
  }
  function arenaAllocFrom(ai, bin, off, len, reserve, tail) {
    const a = arenaCur[ai];
    if (!arenaEnabled || !a.buf || !a.cpu) return -1;
    const ao = arenaRound(a.used, 256);
    if (ao + Math.max(reserve, tail || 0) > a.cap) return -1;
    const n = Math.min(len, reserve);
    if (n > 0) {
      const src = (bin instanceof Uint8Array) ? bin.subarray(off, off + n) : new Uint8Array(bin, off, n);
      a.cpu.set(src, ao);
    }
    if (reserve > n) a.cpu.fill(0, ao + n, ao + reserve);
    a.used = ao + reserve;
    return ao;
  }
  // Transient binding data is keyed by its offset inside the current batch blob (dedupe map is cleared per batch);
  // the view is only materialised when the slice actually has to be copied/uploaded.
  function uniformResource(bin, off, len) {
    const a = arenaCur[ARENA_MAIN];
    if (arenaEnabled) {
      const l2 = Math.min(len, 65536);
      const dk = off * 65536 + l2;
      const hit = uniformDedupe.get(dk);
      if (hit) { stats.arenaDedupeHits = (stats.arenaDedupeHits || 0) + 1; return hit; }
      const reserve = Math.max(16, Math.ceil(l2 / 16) * 16);
      // hasDynamicOffset bindings use a fixed 64 KiB binding range; only the actual struct bytes are allocated/uploaded,
      // the arena always keeps 64 KiB of slack after the last allocation so offset + 64 KiB stays in bounds.
      const ao = arenaAllocFrom(ARENA_MAIN, bin, off, l2, reserve, 65536);
      if (ao >= 0) {
        const rec = { buffer: a.buf, offset: 0, size: 65536, dyn: ao };
        uniformDedupe.set(dk, rec);
        return rec;
      }
    }
    const data = binU8(bin, off, Math.min(len, 65536));
    const buf = makeBuffer(data, GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST, 65536);
    return { buffer: buf, offset: 0, size: 65536, dyn: 0 };
  }
  function storageResource(bin, off, len, size, ro) {
    const ai = ro ? ARENA_MAIN : ARENA_RW;
    const a = arenaCur[ai];
    if (arenaEnabled) {
      const ao = arenaAllocFrom(ai, bin, off, len, Math.max(16, size), size);
      if (ao >= 0) return { buffer: a.buf, offset: 0, size, dyn: ao };
    }
    const data = binU8(bin, off, len);
    const buf = makeBuffer(data, GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST, size);
    return { buffer: buf, offset: 0, size, dyn: 0 };
  }

  // Persistent guest storage buffers (gbufs). Thousands of tiny SSBOs accumulate over a session; one WebGPU buffer each
  // costs a driver allocation (D3D12 aligns buffers to 64 KiB), so small read-only ones are bump/free-list allocated from
  // shared slabs. A buffer ever bound writable gets its own allocation: WebGPU forbids the same buffer being bound with
  // both read-only and read-write storage usage in one dispatch/pass scope.
  // Ranges are recycled: the C++ side emits delbuf for idle ranges, a freed slab range is reused by the next small
  // read-only buffer and a slab with no live ranges is destroyed, so the map stays bounded over a long play session.
  const GBUF_SLAB_MIN = 1 << 20;
  const GBUF_DEDICATED_BYTES = 256 << 10;
  const gbufSlabs = [];              // { buf, cap, bump, free: [{off, cap}], liveBytes }
  function gbufSlabAcquire(cap) {
    for (const slab of gbufSlabs) {
      if (!slab.free.length) continue;
      for (let i = 0; i < slab.free.length; i++) {
        const r = slab.free[i];
        if (r.cap < cap) continue;
        const off = r.off;
        if (r.cap === cap) slab.free.splice(i, 1);
        else { r.off += cap; r.cap -= cap; }
        slab.liveBytes += cap;
        return { slab, off };
      }
    }
    for (let i = gbufSlabs.length - 1; i >= 0; i--) {
      const slab = gbufSlabs[i];
      if (slab.bump + cap <= slab.cap) {
        const off = slab.bump;
        slab.bump += cap;
        slab.liveBytes += cap;
        return { slab, off };
      }
    }
    const sc = Math.max(GBUF_SLAB_MIN, Math.ceil(cap / (1 << 20)) * (1 << 20));
    const usage = GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST | GPUBufferUsage.COPY_SRC;
    let buf;
    try { buf = device.createBuffer({ label: 'nvn ssbo ro slab ' + (sc >> 20) + 'MB', size: sc, usage }); }
    catch (e) { reportError('ssbo slab ' + sc + ': ' + e); return null; }
    const slab = { buf, cap: sc, bump: 0, free: [], liveBytes: 0 };
    const off = slab.bump;
    slab.bump += cap;
    slab.liveBytes += cap;
    gbufSlabs.push(slab);
    stats.gbufSlabs = (stats.gbufSlabs || 0) + 1;
    return { slab, off };
  }
  function gbufFreeSlabRange(slab, off, cap) {
    const idx = gbufSlabs.indexOf(slab);
    if (idx < 0) return;
    slab.liveBytes = Math.max(0, slab.liveBytes - cap);
    if (slab.liveBytes === 0) {
      // Nothing in this slab is live any more: drop it entirely (ranges in its free list die with it).
      gbufSlabs.splice(idx, 1);
      try { slab.buf.destroy(); } catch (_) {}
      return;
    }
    slab.free.push({ off, cap });
    // Coalesce adjacent free ranges so a large buffer can reuse a merged range later.
    slab.free.sort((a, b) => a.off - b.off);
    for (let i = slab.free.length - 1; i > 0; i--) {
      const a = slab.free[i - 1], b = slab.free[i];
      if (a.off + a.cap === b.off) { a.cap += b.cap; slab.free.splice(i, 1); }
    }
  }
  function gbufAlloc(size, label, ro) {
    const usage = GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST | GPUBufferUsage.COPY_SRC;
    if (!ro || size >= GBUF_DEDICATED_BYTES) {
      const buf = device.createBuffer({ label, size, usage });
      stats.gbufDedicated = (stats.gbufDedicated || 0) + 1;
      return { buf, off: 0, cap: size, dedicated: true, slab: null, slot: 0 };
    }
    const cap = Math.ceil(size / 256) * 256;
    const got = gbufSlabAcquire(cap);
    if (!got) return null;
    return { buf: got.slab.buf, off: got.off, cap: size, dedicated: false, slab: got.slab, slot: cap };
  }
  // Release a persistent storage buffer's GPU storage.  Slab ranges are recycled only after the submitted work that may
  // still reference the old bytes has completed, so a rapid grow/evict cannot alias a recorded copy.
  function gbufRelease(rec) {
    if (!rec) return;
    if (rec.dedicated) { if (rec.buf) destroyTexLater(rec.buf); return; }
    const slab = rec.slab, off = rec.off, slot = rec.slot;
    if (!slab || !(slot > 0)) return;
    const finish = () => { try { gbufFreeSlabRange(slab, off, slot); } catch (_) {} };
    try { device.queue.onSubmittedWorkDone().then(finish, finish); } catch (_) { finish(); }
  }
  function getStorageBuffer(key, size, bin, off, len, ro) {
    size = Math.max(16, Math.ceil((size | 0) / 4) * 4);
    let rec = gbufs.get(key);
    if (rec && rec.cap < size) {
      if (pass) endPass();
      endComputePass();
      ensureEnc();
      const newCap = Math.max(size, rec.cap * 2, 256);
      const growRo = ro && !rec.dedicated && newCap < GBUF_DEDICATED_BYTES;
      const na = gbufAlloc(newCap, 'nvn ssbo grow ' + key, growRo);
      if (!na) return null;
      try { enc.copyBufferToBuffer(rec.buf, rec.off, na.buf, na.off, rec.cap); } catch (e) { reportError('ssbo grow copy ' + key + ': ' + e); }
      gbufRelease(rec);
      clearBgCache('ssbo grow');
      rec = { buf: na.buf, off: na.off, cap: na.cap, dedicated: na.dedicated, slab: na.slab, slot: na.slot, lastData: null, gpuWrote: true, lastUse: presentFrame };
      gbufs.set(key, rec);
    }
    if (rec && !ro && !rec.dedicated) {
      // First writable binding of a slab-packed read-only buffer: promote to its own buffer before use.
      if (pass) endPass();
      endComputePass();
      ensureEnc();
      const nb = device.createBuffer({ label: 'nvn ssbo rw ' + key, size: rec.cap,
        usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST | GPUBufferUsage.COPY_SRC });
      try { enc.copyBufferToBuffer(rec.buf, rec.off, nb, 0, rec.cap); } catch (e) { reportError('ssbo promote copy ' + key + ': ' + e); }
      const oldRec = rec;
      clearBgCache('ssbo promote');
      rec = { buf: nb, off: 0, cap: oldRec.cap, dedicated: true, slab: null, slot: 0, lastData: oldRec.lastData, gpuWrote: oldRec.gpuWrote, lastUse: presentFrame };
      gbufs.set(key, rec);
      gbufRelease(oldRec);
      stats.gbufPromoted = (stats.gbufPromoted || 0) + 1;
      stats.gbufDedicated = (stats.gbufDedicated || 0) + 1;
    }
    if (!rec) {
      const a = gbufAlloc(Math.max(size, 256), 'nvn ssbo ' + key, ro);
      if (!a) return null;
      rec = { buf: a.buf, off: a.off, cap: a.cap, dedicated: a.dedicated, slab: a.slab, slot: a.slot, lastData: null, gpuWrote: false, lastUse: presentFrame };
      gbufs.set(key, rec);
      stats.gbufs = (stats.gbufs || 0) + 1;
    }
    if (rec) rec.lastUse = presentFrame;
    if (off !== undefined && len > 0) {
      if (off + len > bin.byteLength) { stats.drawsSkipped++; stats.lastDrawError = 'persistent storage upload oob'; return null; }
      const view = binU8(bin, off, len);
      // A read-only persistent storage buffer that was already uploaded with identical bytes (very common: the same
      // tile/table buffer is bound by every dispatch/draw and every frame) does not need another writeBuffer copy.
      let same = false;
      if (ro && len <= 262144 && !rec.gpuWrote && rec.lastData && rec.lastData.length === len) {
        const p = rec.lastData;
        same = true;
        if (len >= 32 && ((view.byteOffset & 3) === 0)) {
          // Compare four bytes per iteration (the per-byte JS loop over 192-320 byte histogram buffers ran on every
          // dispatch); tail bytes after the last whole word fall back to the byte loop.
          const nw = len >>> 2;
          const pw = new Uint32Array(p.buffer, p.byteOffset, nw);
          const vw = new Uint32Array(view.buffer, view.byteOffset, nw);
          for (let i = 0; i < nw; i++) if (pw[i] !== vw[i]) { same = false; break; }
          if (same) for (let j = nw << 2; j < len; j++) if (p[j] !== view[j]) { same = false; break; }
        } else {
          for (let i = 0; i < len; i++) if (p[i] !== view[i]) { same = false; break; }
        }
      }
      if (same) {
        stats.gbufDedup = (stats.gbufDedup || 0) + 1;
        stats.gbufDedupBytes = (stats.gbufDedupBytes || 0) + len;
      } else {
        try {
          try { device.queue.writeBuffer(rec.buf, rec.off, view); }
          catch (e) { device.queue.writeBuffer(rec.buf, rec.off, view.slice()); }
        } catch (e) { reportError('ssbo upload ' + key + ': ' + e); return null; }
        if (ro && len <= 262144) {
          if (!rec.lastData || rec.lastData.length !== len) rec.lastData = new Uint8Array(len);
          rec.lastData.set(view);
        } else rec.lastData = null;
        rec.gpuWrote = false;
        stats.gbufUploads = (stats.gbufUploads || 0) + 1;
        stats.gbufBytes = (stats.gbufBytes || 0) + len;
      }
    }
    return rec;
  }

  const MIRROR_BLIT_WGSL = `
struct VsOut { @builtin(position) pos: vec4f, @location(0) uv: vec2f };
@vertex fn vs(@builtin(vertex_index) vi: u32) -> VsOut {
  var p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
  var o: VsOut;
  o.pos = vec4f(p[vi], 0.0, 1.0);
  o.uv = vec2f((p[vi].x + 1.0) * 0.5, 1.0 - (p[vi].y + 1.0) * 0.5);
  return o;
}
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_smp: sampler;
@fragment fn fs(in: VsOut) -> @location(0) vec4f {
  return textureSample(src_tex, src_smp, in.uv);
}`;
  function getDepthRectBuf() {
    if (!depthRectBuf) {
      depthRectBuf = device.createBuffer({ label: 'nvn depth resolve rect', size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
      device.queue.writeBuffer(depthRectBuf, 0, new Float32Array([0, 0, 1, 1]));
    }
    return depthRectBuf;
  }
  function ensureDepthMirror(id) {
    const trec = textures.get(id);
    if (!trec) return null;
    trec.lastUse = presentFrame;
    let m = depthMirrors.get(id);
    const mkey = trec.w + 'x' + trec.h + 'x' + trec.d + 'x' + trec.layers + 'x' + trec.mips + '|' + trec.dim;
    if (m && m.key === mkey) return m;
    if (m) { const old = m.tex; m.tex = null; clearBgCache('depth mirror'); device.queue.onSubmittedWorkDone().then(() => { try { old.destroy(); } catch (_) {} }, () => {}); }
    const layers = Math.max(1, trec.dim === '3d' ? (trec.d || 1) : (trec.layers || 1));
    let tex;
    try {
      tex = device.createTexture({
        label: 'nvn depth mirror ' + id, size: { width: trec.w, height: trec.h, depthOrArrayLayers: layers },
        format: 'r32float', mipLevelCount: Math.max(1, trec.mips || 1), sampleCount: 1,
        usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST,
      });
    } catch (e) { reportError('depth mirror create ' + id + ': ' + e); return null; }
    m = { key: mkey, tex, w: trec.w, h: trec.h, layers, mips: Math.max(1, trec.mips || 1), views: new Map() };
    depthMirrors.set(id, m);
    stats.depthMirrors = (stats.depthMirrors || 0) + 1;
    if (stats.depthMirrors <= 30) log('C2 PRESENTER: depth mirror tex ' + id + ' ' + trec.w + 'x' + trec.h + 'x' + layers + ' mips=' + Math.max(1, trec.mips || 1));
    return m;
  }
  function getDepthMirrorView(id, mip, mips, layer, layers, dim, single) {
    const m = ensureDepthMirror(id);
    if (!m) return null;
    const baseMip = Math.max(0, Math.min(m.mips - 1, mip | 0));
    const mipCount = single ? 1 : Math.max(1, Math.min(m.mips - baseMip, (mips | 0) || (m.mips - baseMip)));
    const baseLayer = Math.max(0, Math.min(m.layers - 1, layer | 0));
    let layerCount = Math.max(1, Math.min(m.layers - baseLayer, (layers | 0) || 1));
    if (dim === '2d' || dim === '3d') layerCount = 1;
    const key = baseMip + '|' + mipCount + '|' + baseLayer + '|' + layerCount + '|' + dim;
    let v = m.views.get(key);
    if (!v) {
      try {
        v = m.tex.createView({ dimension: dim, baseMipLevel: baseMip, mipLevelCount: mipCount, baseArrayLayer: dim === '3d' ? 0 : baseLayer, arrayLayerCount: dim === '3d' ? 1 : layerCount });
      } catch (e) { reportError('depth mirror view ' + id + ' ' + key + ': ' + e); return null; }
      m.views.set(key, v);
    }
    return v;
  }
  function encodeDepthResolve(e, id, mip, layer) {
    if (!depthMirrors.has(id)) return false;
    const trec = textures.get(id);
    if (!trec) return false;
    const sv = getView(id, mip, 1, layer, 1, '2d');
    const dv = getDepthMirrorView(id, mip, 1, layer, 1, '2d', true);
    if (!sv || !dv) return false;
    const pipe = getDepthCopyPipeline('r32float', false);
    if (!pipe) return false;
    try {
      const bg = device.createBindGroup({ layout: pipe.getBindGroupLayout(0), entries: [{ binding: 0, resource: sv }, { binding: 1, resource: { buffer: getDepthRectBuf() } }] });
      const rp = e.beginRenderPass({ colorAttachments: [{ view: dv, loadOp: 'clear', storeOp: 'store', clearValue: { r: 0, g: 0, b: 0, a: 0 } }] });
      rp.setPipeline(pipe); rp.setBindGroup(0, bg); rp.draw(3, 1, 0, 0); rp.end();
    } catch (err) { reportError('depth resolve ' + id + ': ' + err); return false; }
    stats.depthResolves = (stats.depthResolves || 0) + 1;
    return true;
  }

  function getCopyBlitPipeline(dstFmt) {
    const key = 'c|' + dstFmt;
    let p = mirrorBlitPipes.get(key);
    if (p !== undefined) return p;
    try {
      const mod = device.createShaderModule({ label: 'nvn copy blit ' + dstFmt, code: COPY_BLIT_WGSL });
      p = device.createRenderPipeline({
        label: 'nvn copy blit ' + dstFmt, layout: 'auto',
        vertex: { module: mod, entryPoint: 'vs' },
        fragment: { module: mod, entryPoint: 'fs', targets: [{ format: dstFmt }] },
        primitive: { topology: 'triangle-list' },
      });
    } catch (e) { reportError('copy blit pipeline ' + dstFmt + ': ' + e); p = null; }
    mirrorBlitPipes.set(key, p);
    return p;
  }
  function getBoxDownsamplePipeline(dstFmt) {
    const key = 'box|' + dstFmt;
    let p = mirrorBlitPipes.get(key);
    if (p !== undefined) return p;
    try {
      const mod = device.createShaderModule({ label: 'nvn box downsample ' + dstFmt, code: BOX_DOWNSAMPLE_WGSL });
      p = device.createRenderPipeline({
        label: 'nvn box downsample ' + dstFmt, layout: 'auto',
        vertex: { module: mod, entryPoint: 'vs' },
        fragment: { module: mod, entryPoint: 'fs', targets: [{ format: dstFmt }] },
        primitive: { topology: 'triangle-list' },
      });
    } catch (e) { reportError('box downsample pipeline ' + dstFmt + ': ' + e); p = null; }
    mirrorBlitPipes.set(key, p);
    return p;
  }
  function getDepthCopyPipeline(dstFmt, linear) {
    const key = 'd|' + dstFmt + '|' + (linear ? 1 : 0);
    let p = mirrorBlitPipes.get(key);
    if (p !== undefined) return p;
    try {
      const mod = device.createShaderModule({ label: 'nvn depth copy ' + key, code: DEPTH_COPY_WGSL(linear) });
      p = device.createRenderPipeline({
        label: 'nvn depth copy ' + key, layout: 'auto',
        vertex: { module: mod, entryPoint: 'vs' },
        fragment: { module: mod, entryPoint: 'fs', targets: [{ format: dstFmt }] },
        primitive: { topology: 'triangle-list' },
      });
    } catch (e) { reportError('depth copy pipeline ' + key + ': ' + e); p = null; }
    mirrorBlitPipes.set(key, p);
    return p;
  }

  function getMirrorBlitPipeline(dstFmt) {
    let p = mirrorBlitPipes.get(dstFmt);
    if (p) return p;
    try {
      const mod = device.createShaderModule({ label: 'nvn mirror blit ' + dstFmt, code: MIRROR_BLIT_WGSL });
      p = device.createRenderPipeline({
        label: 'nvn mirror blit ' + dstFmt,
        layout: 'auto',
        vertex: { module: mod, entryPoint: 'vs' },
        fragment: { module: mod, entryPoint: 'fs', targets: [{ format: dstFmt }] },
        primitive: { topology: 'triangle-list' },
      });
    } catch (e) { reportError('mirror blit pipeline ' + dstFmt + ': ' + e); p = null; }
    mirrorBlitPipes.set(dstFmt, p);
    return p;
  }

  function getStorageMirror(id, mirrorFmt, mip, layer, dim) {
    const trec = textures.get(id);
    if (!trec) return null;
    trec.lastUse = presentFrame;
    trec.usedStorage = (trec.usedStorage || 0) + 1;
    let m = storageMirrors.get(id);
    const mkey = mirrorFmt + '|' + trec.w + 'x' + trec.h + 'x' + trec.d + 'x' + trec.layers + 'x' + trec.mips + '|' + trec.dim;
    if (!m || m.key !== mkey) {
      if (pass) endPass();
      if (m) { clearBgCache('storage mirror'); try { m.tex.destroy(); } catch (_) {} }
      const layers = Math.max(1, trec.dim === '3d' ? (trec.d || 1) : (trec.layers || 1));
      let tex;
      try {
        tex = device.createTexture({
          label: 'nvn storage mirror ' + id + ' ' + mirrorFmt,
          size: { width: trec.w, height: trec.h, depthOrArrayLayers: layers },
          format: mirrorFmt, mipLevelCount: Math.max(1, Math.min(trec.mips || 1, 16)), sampleCount: 1,
          dimension: trec.dim === '3d' ? '3d' : '2d',
          usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST,
        });
      } catch (e) { reportError('storage mirror create ' + id + ' ' + mirrorFmt + ': ' + e); return null; }
      m = { key: mkey, tex, fmt: mirrorFmt, w: trec.w, h: trec.h, layers, mips: Math.max(1, Math.min(trec.mips || 1, 16)), dim: trec.dim, views: new Map(), dirty: false, dirtyMips: new Set() };
      storageMirrors.set(id, m);
      stats.storageMirrors = (stats.storageMirrors || 0) + 1;
      log('C2 PRESENTER: storage mirror tex ' + id + ' actual=' + trec.fmt + ' mirror=' + mirrorFmt + ' ' + trec.w + 'x' + trec.h + 'x' + layers);
    }
    const vk = mip + '|' + layer + '|' + dim;
    let v = m.views.get(vk);
    if (!v) {
      try {
        const d = { dimension: dim, baseMipLevel: Math.max(0, Math.min(m.mips - 1, mip | 0)), mipLevelCount: 1, baseArrayLayer: 0, arrayLayerCount: 1 };
        if (dim !== '3d') { d.baseArrayLayer = Math.max(0, Math.min(m.layers - 1, layer | 0)); }
        if (dim === 'cube') d.arrayLayerCount = 6;
        else if (dim === '2d-array' || dim === 'cube-array') d.arrayLayerCount = Math.max(1, m.layers - d.baseArrayLayer);
        v = m.tex.createView(d);
      } catch (e) { reportError('storage mirror view ' + id + ' ' + vk + ': ' + e); return null; }
      m.views.set(vk, v);
    }
    return v;
  }

  function syncStorageMirror(id) {
    const m = storageMirrors.get(id);
    if (!m || !m.dirty || !m.dirtyMips || !m.dirtyMips.size) return;
    const mips = Array.from(m.dirtyMips);
    m.dirty = false;
    m.dirtyMips.clear();
    const trec = textures.get(id);
    if (!trec) return;
    if (pass) endPass();
    endComputePass();
    ensureEnc();
    const pipe = getMirrorBlitPipeline(trec.fmt);
    if (!pipe) return;
    const layers = Math.max(1, Math.min(trec.dim === '3d' ? (trec.d || 1) : (trec.layers || 1), m.layers));
    for (const mip of mips) {
      if (mip < 0 || mip >= m.mips || mip >= (trec.mips || 1)) continue;
      for (let layer = 0; layer < layers; layer++) {
        let sv, dv;
        trec.lastUse = presentFrame;
        if (!ensureTex(trec)) return;
        try {
          sv = m.tex.createView({ dimension: '2d', baseMipLevel: mip, mipLevelCount: 1, baseArrayLayer: layer, arrayLayerCount: 1 });
          dv = trec.tex.createView({ dimension: '2d', baseMipLevel: mip, mipLevelCount: 1, baseArrayLayer: layer, arrayLayerCount: 1 });
        } catch (e) { reportError('storage mirror blit views ' + id + ' mip ' + mip + ' layer ' + layer + ': ' + e); continue; }
        let bg;
        try {
          bg = device.createBindGroup({ layout: pipe.getBindGroupLayout(0), entries: [{ binding: 0, resource: sv }, { binding: 1, resource: blitSampler }] });
        } catch (e) { reportError('storage mirror blit bg ' + id + ': ' + e); continue; }
        try {
          const rp = enc.beginRenderPass({ colorAttachments: [{ view: dv, loadOp: 'clear', storeOp: 'store', clearValue: { r: 0, g: 0, b: 0, a: 0 } }] });
          rp.setPipeline(pipe);
          rp.setBindGroup(0, bg);
          rp.draw(3, 1, 0, 0);
          rp.end();
        } catch (e) { reportError('storage mirror blit pass ' + id + ': ' + e); continue; }
      }
    }
    stats.mirrorSyncs = (stats.mirrorSyncs || 0) + 1;
  }

  // Read+write storage textures are split by the runtime into a write-only storage binding plus a sampled binding at
  // another binding number.  WebGPU forbids binding the same texture subresource as both sampled and writable in one
  // compute pass, so the sampled side reads a snapshot copied from the source texture just before the dispatch.
  const readSnapshots = new Map(); // "id|mip|layer" -> { tex, view, w, h, fmt }
  function getReadSnapshotView(bd) {
    const id = bd.id | 0, mip = bd.mip | 0, layer = bd.layer | 0;
    const s = readSnapshots.get(id + '|' + mip + '|' + layer);
    return s ? s.view : null;
  }
  function prepareReadSnapshots(binds) {
    for (const bd of (binds || [])) {
      if (!bd || !bd.rd || bd.id === undefined) continue;
      const id = bd.id | 0, mip = bd.mip | 0, layer = bd.layer | 0;
      const rec = textures.get(id);
      if (!rec) continue;
      if (rec.dim !== '2d' || /depth|stencil|^bc|^etc2|^astc|uint|sint/.test(rec.fmt)) continue;
      if (/^(rgba32|rg32|r32)/.test(rec.fmt)) continue;   // not filterable: layout sampleType "float" would reject the view
      const mw = Math.max(1, rec.w >> mip), mh = Math.max(1, rec.h >> mip);
      const k = id + '|' + mip + '|' + layer;
      let s = readSnapshots.get(k);
      if (!s || s.w !== mw || s.h !== mh || s.fmt !== rec.fmt) {
        if (s) { clearBgCache('read snapshot'); try { s.tex.destroy(); } catch (_) {} }
        let tex;
        try {
          tex = device.createTexture({
            label: 'nvn read snapshot ' + k, size: { width: mw, height: mh, depthOrArrayLayers: 1 },
            format: rec.fmt, mipLevelCount: 1, sampleCount: 1, dimension: '2d',
            usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
          });
          s = { tex, view: tex.createView({ dimension: '2d', baseMipLevel: 0, mipLevelCount: 1, baseArrayLayer: 0, arrayLayerCount: 1 }), w: mw, h: mh, fmt: rec.fmt };
        } catch (e) { reportError('read snapshot create ' + k + ' ' + rec.fmt + ': ' + e); continue; }
        readSnapshots.set(k, s);
        if ((stats.readSnapshots || 0) < 4) { stats.readSnapshots = (stats.readSnapshots || 0) + 1; log('C2 PRESENTER: read snapshot tex ' + k + ' ' + rec.fmt + ' ' + mw + 'x' + mh); }
      }
      if (!ensureTex(rec)) continue;
      rec.lastUse = presentFrame;
      if (pass) endPass();
      endComputePass();
      ensureEnc();
      try {
        enc.copyTextureToTexture({ texture: rec.tex, mipLevel: mip, origin: { x: 0, y: 0, z: layer } },
                                 { texture: s.tex, mipLevel: 0, origin: { x: 0, y: 0, z: 0 } }, { width: mw, height: mh, depthOrArrayLayers: 1 });
        stats.readSnapshotCopies = (stats.readSnapshotCopies || 0) + 1;
      } catch (e) {
        if ((stats.snapErr || 0) < 4) { stats.snapErr = (stats.snapErr || 0) + 1; reportError('read snapshot copy ' + k + ': ' + e); }
      }
    }
  }

  // Render passes need at least one attachment.  NVN draws whose fragment shader writes only storage images/buffers have
  // no render target at all; they run against a throwaway rgba8unorm attachment sized to the draw's viewport/scissor.
  const dummyTargets = new Map();
  function getDummyTargetView(w, h) {
    const W = Math.max(1, Math.min(8192, Math.ceil(w))), H = Math.max(1, Math.min(8192, Math.ceil(h)));
    const key = W + 'x' + H;
    let d = dummyTargets.get(key);
    if (!d) {
      try {
        const tex = device.createTexture({
          label: 'nvn zero-target attachment ' + key, size: { width: W, height: H, depthOrArrayLayers: 1 },
          format: 'rgba8unorm', mipLevelCount: 1, sampleCount: 1, usage: GPUTextureUsage.RENDER_ATTACHMENT,
        });
        d = { tex, view: tex.createView(), w: W, h: H };
      } catch (e) { reportError('zero-target attachment ' + key + ': ' + e); return null; }
      dummyTargets.set(key, d);
    }
    return d.view;
  }

  function describeBinds(binds) {
    return (binds || []).map(b => b.g + ':' + b.b + '=' + (b.id !== undefined ? ('t' + b.id) : (b.z ? 'z' : (b.sup ? 'sup' : (b.drv ? ('drv' + (b.off !== undefined ? ('+' + b.off + '/' + b.len) : '')) : (b.sm ? 'sm' : (b.addr ? ('buf' + b.addr) : ('off' + b.off + '/' + b.len)))))))).join(' ');
  }

  function computeBindGroups(rec, binds, bin) {
    const groupsNeeded = rec.layouts.length;
    const bindsByGroup = new Map();
    for (const bd0 of (binds || [])) {
      const bd = (rec.rtRemap && bd0 && bd0.g >= 3) ? Object.assign({}, bd0, { g: 2, b: 100 + bd0.b }) : bd0;
      if (!bindsByGroup.has(bd.g)) bindsByGroup.set(bd.g, []);
      bindsByGroup.get(bd.g).push(bd);
    }
    const bindGroups = [];
    for (let g = 0; g < groupsNeeded; g++) {
      const entries = [];
      const list = bindsByGroup.get(g) || [];
      for (const bd of list) {
        const le = rec.layout.find((e) => e.g === g && e.b === bd.b);
        if (!le) continue;
        let resource = null;
        if (le.k === 'u') {
          if (bd.sup) resource = { buffer: supportBuf, offset: 0, size: 65536 };
          else if (bd.drv) {
            if (bd.off !== undefined && bd.len > 0) {
              if (bd.off + bd.len > bin.byteLength) return { err: 'drv c0 oob' };
              resource = uniformResource(bin, bd.off, bd.len);
            } else resource = { buffer: driverBuf, offset: 0, size: 65536 };
          } else if (bd.z || bd.off === undefined) resource = { buffer: zeroUniform, offset: 0, size: 65536 };
          else {
            const len = Math.min(bd.len, 65536);
            if (bd.off + len > bin.byteLength) return { err: 'uniform oob' };
            resource = uniformResource(bin, bd.off, len);
          }
        } else if (le.k === 's') {
          if (bd.z || (bd.addr === undefined && bd.off === undefined)) resource = { buffer: zeroStorage, offset: 0, size: 65536 };
          else if (bd.addr !== undefined) {
            const size = Math.max(16, Math.ceil((bd.size | 0) / 4) * 4);
            const rec2 = getStorageBuffer(bd.addr, size, bin, bd.off, bd.len, !!le.ro);
            if (!rec2) return { err: 'storage upload failed' };
            if (!le.ro) rec2.gpuWrote = true;
            resource = { buffer: rec2.buf, offset: rec2.off || 0, size };
          } else {
            const len = bd.len;
            if (bd.off + len > bin.byteLength) return { err: 'storage oob' };
            const size = bd.sread ? 65536 : Math.max(16, Math.ceil(len / 4) * 4);
            resource = storageResource(bin, bd.off, len, size, !!le.ro);
          }
        } else if (le.k === 'sm') {
          resource = (typeof bd.sm === 'number') ? getSamplerForId(bd.sm, le.nf) : getSamplerFor(bd.sm, le.nf);
          if (!resource) return { err: 'sampler' };
        } else if (le.k === 't') {
          let v = null;
          if (bd.rd) {
            v = getReadSnapshotView(bd);
          } else if (bd.id) {
            if (bd.dm) v = getDepthMirrorView(bd.id | 0, bd.mip, bd.mips, bd.layer, bd.layers, bd.dim, false);
            else if (bd.mir) v = getStorageMirror(bd.id | 0, bd.mfmt, bd.mip | 0, bd.layer | 0, bd.dim);
            else { syncStorageMirror(bd.id | 0); v = getView(bd.id, bd.mip, bd.mips, bd.layer, bd.layers, bd.dim); }
          }
          if (!v) v = getFallbackView(le);
          resource = v;
        } else if (le.k === 'stx') {
          let v = null;
          if (bd.id) {
            if (bd.mir) v = getStorageMirror(bd.id | 0, le.fmt, bd.mip, bd.layer, bd.dim);
            else v = getView(bd.id, bd.mip, 1, bd.layer, 1, bd.dim, le.fmt);
          }
          if (!v) v = getFallbackView(le);
          resource = v;
        }
        if (!resource) return { err: 'no resource for binding ' + g + ':' + bd.b };
        entries.push({ binding: bd.b, resource: (le.k === 'u' || le.k === 's') ? staticBinding(resource) : resource });
      }
      if (entries.length !== rec.layout.filter((e) => e.g === g).length) return { err: 'bind count mismatch g=' + g };
      // Cache the group by layout + concrete resources (same idea as the draw bind-group cache). Buffer bindings are
      // encoded as buffer id/offset/size; samplers, views and samplers by object id. Transient one-shot buffers (blob
      // fallbacks etc.) are never cached.
      let ck = 'L' + objId(rec.layouts[g]) + '|', cacheable = true;
      for (const e of entries) {
        const r = e.resource;
        if (r && r.buffer) {
          if (transientBufs.has(r.buffer)) cacheable = false;
          ck += e.binding + ':B' + objId(r.buffer) + ':' + (r.offset || 0) + ':' + (r.size || 0) + ';';
        } else ck += e.binding + ':V' + objId(r) + ';';
      }
      let bg = cacheable ? cbgCache.get(ck) : null;
      if (bg) stats.cbgHit = (stats.cbgHit || 0) + 1;
      else {
        try {
          bg = device.createBindGroup({ label: 'nvn compute group ' + g, layout: rec.layouts[g], entries });
        } catch (e) {
          return { err: 'createBindGroup g' + g + ': ' + String(e).slice(0, 160) };
        }
        stats.cbgNew = (stats.cbgNew || 0) + 1;
        if (cacheable) {
          if (cbgCache.size >= 16000) { cbgCache.clear(); stats.cbgClear = (stats.cbgClear || 0) + 1; }
          cbgCache.set(ck, bg);
        }
      }
      bindGroups.push(bg);
    }
    return { groups: bindGroups };
  }

  // GPU->guest readback records.  Serialized through gpuSyncChain: concurrent publications used to pick the same
  // sequence/slot, leaving a consumed slot non-zero and stalling the ring.  (Writeback is opt-in via nxDebug.gpuSyncWriteback.)
  function publishGpuSync(list) {
    if (!syncBlockAddr || !list || !list.length) return;
    const run = () => publishGpuSyncNow(list);
    gpuSyncChain = gpuSyncChain.then(run, run).catch((e) => {
      const sd = window.__nxSyncDbg = window.__nxSyncDbg || { ok: 0, skip: 0, err: '' };
      sd.err = String(e).slice(0, 160);
    });
  }
  async function publishGpuSyncNow(list) {
    const wm = window.__nxWasmMemory;
    if (!wm || !wm.buffer) return;
    const base = syncBlockAddr >>> 0;
    const i32 = new Int32Array(wm.buffer), u32 = new Uint32Array(wm.buffer), u8 = new Uint8Array(wm.buffer);
    for (const [key, size] of list) {
      const rec = gbufs.get(key);
      if (!rec || !(size > 0) || size > 1024) continue;
      const slash = key.indexOf('/');
      const gaddr = parseInt(key.slice(0, slash), 16);
      if (!(gaddr >= 0)) continue;
      const seq = gpuSyncSeq + 1, slot = (seq - 1) % 32, rb0 = base + 16 + slot * 1040;
      const sd = window.__nxSyncDbg = window.__nxSyncDbg || { ok: 0, skip: 0, err: '' };
      if (Atomics.load(i32, rb0 >> 2) !== 0) { sd.skip++; continue; }   // slot still unconsumed by C++
      let rb = null;
      try {
        await device.queue.onSubmittedWorkDone();
        rb = device.createBuffer({ size: 1024, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
        const e2 = device.createCommandEncoder();
        e2.copyBufferToBuffer(rec.buf, rec.off || 0, rb, 0, Math.min(1024, rec.cap));
        device.queue.submit([e2.finish()]);
        await rb.mapAsync(GPUMapMode.READ);
        const src = new Uint8Array(rb.getMappedRange());
        gpuSyncSeq = seq;
        u32[(rb0 + 4) >> 2] = gaddr % 4294967296;
        u32[(rb0 + 8) >> 2] = Math.floor(gaddr / 4294967296);
        u32[(rb0 + 12) >> 2] = size | 0;
        u8.set(src.subarray(0, size), rb0 + 16);
        Atomics.store(i32, rb0 >> 2, seq);
        Atomics.store(i32, base >> 2, seq);
        sd.ok++;
      } catch (e) {
        sd.err = String(e).slice(0, 160);
      } finally { try { rb?.unmap(); rb?.destroy(); } catch (_) {} }
    }
  }
  function handleDispatch(c, bin) {
    if (nxDebug.trace) { stats.traceBuf = stats.traceBuf || []; stats.traceBuf.push('disp' + c.pipe); }
    if (nxDebug.skipAllDispatches) return;
    const rec = pipelines.get(c.pipe);
    if (!rec || rec.evicted || !rec.compute) { stats.dispSkipped = (stats.dispSkipped || 0) + 1; return; }
    rec.lastUse = presentFrame;
    let binds = c.binds || [];
    if (nxDebug.watchDispatch && nxDebug.watchDispatch.includes(c.pipe) && bin) {
      stats.wdN = stats.wdN || {};
      stats.wdN[c.pipe] = (stats.wdN[c.pipe] || 0) + 1;
      if (stats.wdN[c.pipe] <= 3) {
        let s = '';
        for (const bd of binds) {
          if (!bd) continue;
          if (bd.id !== undefined) s += ' ' + bd.g + ':' + bd.b + '=t' + bd.id + (bd.mir ? 'm' : '') + (bd.wr ? 'w' : '');
          else if (bd.off !== undefined && bd.len !== undefined && bd.len <= 4096 && bd.off + bd.len <= bin.byteLength) {
            try {
              const dv = binDV(bin, bd.off, Math.min(bd.len, 64));
              const fl = [];
              for (let q = 0; q + 4 <= dv.byteLength && fl.length < 16; q += 4) fl.push(Number(dv.getFloat32(q, true).toPrecision(4)));
              s += ' ' + bd.g + ':' + bd.b + '=[' + fl.join(',') + ']';
            } catch (_) { s += ' ' + bd.g + ':' + bd.b + '=u'; }
          } else s += ' ' + bd.g + ':' + bd.b + '=' + (bd.sup ? 'sup' : bd.drv ? 'drv' : bd.z ? 'z' : (bd.sm ? 'sm' : (bd.off + '/' + bd.len)));
        }
        log('C2 WDISP#' + stats.wdN[c.pipe] + ' pipe=' + c.pipe + ' g=' + JSON.stringify(c.g) + ' binds:' + s);
      }
    }
    // A compute dispatch may sample and write the same texture (NVN leaves this order well-defined; WebGPU forbids a
    // texture from being both a sampled binding and a writable storage texture in one usage scope).  Snapshot the sampled
    // side before the dispatch so the read observes the pre-dispatch contents.
    {
      const written = new Set();
      for (const bd of binds) {
        if (!bd || bd.id === undefined) continue;
        const g = (rec.rtRemap && bd.g >= 3) ? 2 : bd.g, b = (rec.rtRemap && bd.g >= 3) ? 100 + bd.b : bd.b;
        const le = rec.layout.find((e) => e.g === g && e.b === b);
        if (le && le.k === 'stx' && le.acc !== 'read') written.add(bd.id | 0);
      }
      if (written.size) {
        let copy = null;
        for (let i = 0; i < binds.length; i++) {
          const bd = binds[i];
          if (!bd || bd.id === undefined || bd.rd || bd.dm || bd.mir || !written.has(bd.id | 0)) continue;
          const g = (rec.rtRemap && bd.g >= 3) ? 2 : bd.g, b = (rec.rtRemap && bd.g >= 3) ? 100 + bd.b : bd.b;
          const le = rec.layout.find((e) => e.g === g && e.b === b);
          if (!le || le.k !== 't') continue;
          if (!copy) copy = binds.slice();
          copy[i] = Object.assign({}, bd, { rd: true });
        }
        if (copy) binds = copy;
      }
    }
    for (const bd of binds) if (bd && bd.id !== undefined) flushPendingClears(bd.id | 0);
    if (rec.rt && dirtyMirrors.size) flushDirtyMirrors();
    if (pass) endPass();
    ensureEnc();
    prepareReadSnapshots(binds);
    const br = computeBindGroups(rec, binds, bin);
    if (br && !br.err) {
      for (const bd of binds) {
        if (!bd || bd.addr === undefined || !(bd.size > 0) || bd.size > 1024) continue;
        const g = (rec.rtRemap && bd.g >= 3) ? 2 : bd.g, b = (rec.rtRemap && bd.g >= 3) ? 100 + bd.b : bd.b;
        const le = rec.layout.find((e) => e.g === g && e.b === b);
        if (nxDebug.gpuSyncWriteback && le && le.k === 's' && !le.ro) curBatchGbufSync.set(bd.addr, bd.size | 0);
      }
    }
    if (!br.err) {
      for (const bd of binds) if (bd && bd.wr && bd.id !== undefined) {
        const id0 = bd.id | 0;
        if (bd.mir) { const m = storageMirrors.get(id0); if (m) { m.dirty = true; m.dirtyMips.add(bd.mip | 0); } }
        const r0 = textures.get(id0); if (r0) r0.uniform = null;
      }
    }
    if (br.err) {
      stats.dispSkipped = (stats.dispSkipped || 0) + 1;
      stats.lastDrawError = 'dispatch: ' + br.err;
      if ((stats.dispSkipped || 0) <= 6) reportError('dispatch pipe ' + c.pipe + ': ' + br.err);
      return;
    }
    try {
      if (!cpass) {
        try { cpass = enc.beginComputePass(resourceTable ? { resourceTable } : {}); }
        catch (e) { cpass = enc.beginComputePass({}); }
        // A compute pass needs an explicit setResourceTable call (the beginComputePass descriptor's resourceTable alone
        // does not satisfy the pipeline's usesResourceTable validation).
        if (resourceTable && typeof cpass.setResourceTable === 'function') {
          try { cpass.setResourceTable(resourceTable); } catch (_) {}
        }
        cpassPipe = null;
        stats.computePassStarts = (stats.computePassStarts || 0) + 1;
      }
      if (cpassPipe !== rec.pipe) { cpass.setPipeline(rec.pipe); cpassPipe = rec.pipe; }
      for (let g = 0; g < br.groups.length; g++) cpass.setBindGroup(g, br.groups[g]);
      cpass.dispatchWorkgroups(Math.max(1, c.g[0] | 0), Math.max(1, c.g[1] | 0), Math.max(1, c.g[2] | 0));
      stats.dispatches = (stats.dispatches || 0) + 1;
      stats.dispatchDrawn = (stats.dispatchDrawn || 0) + 1;
      if (stats.dispatches <= 6)
        log('C2 PRESENTER: dispatch #' + stats.dispatches + ' pipe ' + c.pipe + ' g=' + JSON.stringify(c.g) + ' cs=' + String(rec.cs).slice(0, 12) + ' binds=[' + describeBinds(binds) + ']');
    } catch (e) {
      endComputePass();
      stats.dispSkipped = (stats.dispSkipped || 0) + 1;
      stats.lastDrawError = 'dispatch: ' + e;
      if ((stats.dispSkipped || 0) <= 6) reportError('dispatch pipe ' + c.pipe + ' threw: ' + e);
    }
  }

  function handleDraw(d, bin) {
    const prec = pipelines.get(d.pipe);
    if (!prec || prec.evicted) {
      stats.drawsSkipped++;
      if (!stats.missPipe) stats.missPipe = new Map();
      stats.missPipe.set(d.pipe, (stats.missPipe.get(d.pipe) || 0) + 1);
      return;
    }
    if (prec.compute) {
      stats.drawsSkipped++;
      stats.computeDrawMismatch = (stats.computeDrawMismatch || 0) + 1;
      return;
    }
    prec.lastUse = presentFrame;
    if (nxDebug.skipAllDraws) return;
    if (nxDebug.skipPipe && nxDebug.skipPipe.includes(d.pipe)) return;
    if (nxDebug.skipShaders && (nxDebug.skipShaders.includes(prec.vs.slice(0, 6)) || nxDebug.skipShaders.includes(prec.fs.slice(0, 6)))) return;
    stats.draws++;
    // render target list: trim trailing nulls
    let rt = (d.rt || []).slice();
    while (rt.length && rt[rt.length - 1] === null) rt.pop();
    if (nxDebug.skipTargets && rt.some((t) => t && nxDebug.skipTargets.includes(t.id))) return;
    if (nxDebug.skipNoColor && rt.length === 0) return;
    endComputePass();  // a draw needs the encoder outside any compute pass
    if (!stats.firstDraw) stats.firstDraw = {};
    if (!stats.firstDraw[d.pipe]) {
      stats.firstDraw[d.pipe] = 1;
      const bsum = (d.binds || []).map(b => b.g + ':' + b.b + '=' + (b.id !== undefined ? ('t' + b.id) : (b.z ? 'z' : (b.sup ? 'sup' : ((b.sm ? 'sm' : 'off' + b.off + '/' + b.len)))))).join(' ');
      log('C2 PRESENTER: firstdraw pipe ' + d.pipe + ' rt=' + JSON.stringify(rt) + ' dp=' + JSON.stringify(d.dp || null) + ' vp=' + JSON.stringify(d.vp) + ' sc=' + JSON.stringify(d.sc) + ' dr=' + JSON.stringify(d.dr) + ' vb=' + JSON.stringify((d.vb || []).map(v => v.slot + ':' + v.len)) + ' binds=[' + bsum + ']');
    }
    if (nxDebug.watchDrawPipes && nxDebug.watchDrawPipes.includes(d.pipe)) {
      stats.wddN = stats.wddN || {};
      stats.wddN[d.pipe] = (stats.wddN[d.pipe] || 0) + 1;
      if (stats.wddN[d.pipe] <= 2 && bin) {
        let s = 'rt=' + (rt[0] ? rt[0].id : 'none');
        for (const bd of (d.binds || [])) {
          if (!bd) continue;
          if (bd.id !== undefined) { s += ' ' + bd.g + ':' + bd.b + '=t' + bd.id; continue; }
          if (bd.sup) { s += ' ' + bd.g + ':' + bd.b + '=sup'; continue; }
          if (bd.z) { s += ' ' + bd.g + ':' + bd.b + '=z'; continue; }
          if (bd.drv) { s += ' ' + bd.g + ':' + bd.b + '=drv'; continue; }
          if (bd.sm) { s += ' ' + bd.g + ':' + bd.b + '=sm'; continue; }
          if (bd.off !== undefined && bd.len !== undefined) {
            const n = Math.min(bd.len, 72);
            if (bd.off + n <= bin.byteLength) {
              const dv = binDV(bin, bd.off, n);
              const fl = [];
              for (let q = 0; q + 4 <= n && fl.length < 18; q += 4) fl.push(Number(dv.getFloat32(q, true).toPrecision(4)));
              s += ' ' + bd.g + ':' + bd.b + '=[' + fl.join(',') + ']';
            } else s += ' ' + bd.g + ':' + bd.b + '=oob';
          }
        }
        log('C2 WDD#' + stats.wddN[d.pipe] + ' pipe=' + d.pipe + ' ' + s);
      }
    }
    if (nxDebug.trackDeps) {
      let dep = stats.pipeDeps[d.pipe];
      if (!dep) dep = stats.pipeDeps[d.pipe] = { t: {}, s: {} };
      if (rt[0]) dep.t[rt[0].id] = (dep.t[rt[0].id] || 0) + 1;
      for (const bd of (d.binds || [])) if (bd && bd.id !== undefined) dep.s[bd.id] = (dep.s[bd.id] || 0) + 1;
    }
    if (nxDebug.trace) {
      stats.traceBuf = stats.traceBuf || [];
      let sig = d.pipe + '>' + (rt[0] ? rt[0].id : (d.dp ? 'd' + d.dp.id : 'none'));
      if (nxDebug.traceDetail) {
        const ss = [];
        for (const bd of (d.binds || [])) if (bd && bd.id !== undefined) ss.push(bd.id);
        ss.sort((a, b) => a - b);
        sig += '[' + ss.join(',') + ']';
      }
      stats.traceBuf.push(sig);
    }


    const _T = stats.dT; let _ts = performance.now();
    // bind groups: C++ emits one bind entry per layout entry in layout order, already grouped and sorted by (group, binding)
    const bindGroups = new Array(prec.layouts.length);
    const groupDyns = new Array(prec.layouts.length);
    const bindsArr = d.binds || [];
    const layout = prec.layout, layoutDyn = prec.layoutDyn;
    for (const grp of prec.groupPlan) {
      const g = grp.g;
      const idxs = grp.idx, nb = idxs.length;
      let key = grp.prefix;
      let cacheable = bgCacheEnabled;
      let dyns = null;
      for (let q = 0; q < nb; q++) {
        const k = idxs[q];
        const le = layout[k];
        const bd = bindsArr[k];
        if (!bd || bd.g !== le.g || bd.b !== le.b) { stats.drawsSkipped++; stats.lastDrawError = 'bind order mismatch k=' + k; return; }
        let resource = null, kind = 2;
        const lk = le.k;
        if (lk === 'u') {
          kind = 0;
          if (bd.sup) resource = resSupport;
          else if (bd.drv) {
            if (bd.off !== undefined && bd.len > 0 && bd.off + bd.len <= bin.byteLength) resource = uniformResource(bin, bd.off, bd.len);
            else resource = resDriver;
          } else if (bd.z || bd.off === undefined) resource = resZeroU;
          else {
            const len = Math.min(bd.len, 65536);
            if (bd.off + len > bin.byteLength) { stats.drawsSkipped++; stats.lastDrawError = 'uniform oob'; return; }
            resource = uniformResource(bin, bd.off, len);
          }
        } else if (lk === 's') {
          kind = 0;
          if (bd.z || (bd.addr === undefined && bd.off === undefined)) resource = resZeroS;
          else if (bd.addr !== undefined) {
            const size = Math.max(16, Math.ceil((bd.size | 0) / 4) * 4);
            const recS = getStorageBuffer(bd.addr, size, bin, bd.off, bd.len, !!le.ro);
            if (!recS) { stats.drawsSkipped++; stats.lastDrawError = 'persistent storage'; return; }
            if (!le.ro) recS.gpuWrote = true;
            resource = { buffer: recS.buf, offset: recS.off || 0, size, dyn: 0 };
          } else {
            const len = bd.len;
            if (bd.off + len > bin.byteLength) { stats.drawsSkipped++; stats.lastDrawError = 'storage oob'; return; }
            const size = bd.sread ? 65536 : Math.max(16, Math.ceil(len / 4) * 4);
            resource = storageResource(bin, bd.off, len, size, !!le.ro);
          }
        } else if (lk === 'sm') {
          kind = 1;
          resource = (typeof bd.sm === 'number') ? getSamplerForId(bd.sm, le.nf) : getSamplerFor(bd.sm, le.nf);
          if (!resource) { stats.drawsSkipped++; return; }
        } else if (lk === 't') {
          let v = null;
          if (bd.id) {
            if (bd.dm) v = getDepthMirrorView(bd.id | 0, bd.mip, bd.mips, bd.layer, bd.layers, bd.dim, false);
            else { syncStorageMirror(bd.id | 0); v = getView(bd.id, bd.mip, bd.mips, bd.layer, bd.layers, bd.dim); }
          }
          if (!v) v = getFallbackView(le);
          resource = v;
        } else if (lk === 'stx') {
          let v = null;
          if (bd.id) {
            if (bd.mir) v = getStorageMirror(bd.id | 0, le.fmt, bd.mip | 0, bd.layer | 0, bd.dim);
            else { syncStorageMirror(bd.id | 0); v = getView(bd.id, bd.mip, 1, bd.layer, 1, bd.dim, le.fmt); }
          }
          if (!v) v = getFallbackView(le);
          resource = v;
        }
        if (!resource) { stats.drawsSkipped++; return; }
        _drawRes[q] = resource; _drawKind[q] = kind;
        if (kind === 0) {
          if (layoutDyn[k]) {
            key += bd.b + ':b' + objId(resource.buffer) + ':' + resource.size + ';';
            (dyns || (dyns = [])).push(resource.dyn || 0);
          } else {
            const off = (resource.offset || 0) + (resource.dyn || 0), size = resource.size;
            key += bd.b + ':B' + objId(resource.buffer) + ':' + off + ':' + size + ';';
          }
          if (transientBufs.has(resource.buffer)) cacheable = false;
        } else if (kind === 1) {
          key += bd.b + ':s' + objId(resource) + ';';
        } else {
          key += bd.b + ':v' + objId(resource) + ';';
        }
      }
      let bg = cacheable ? bgCache.get(key) : null;
      if (bg) stats.bgHit = (stats.bgHit || 0) + 1;
      else {
        let entries;
        try {
          entries = new Array(nb);
          for (let q = 0; q < nb; q++) {
            const bd = bindsArr[idxs[q]], resource = _drawRes[q], kind = _drawKind[q];
            if (kind !== 0) entries[q] = { binding: bd.b, resource };
            else if (layoutDyn[idxs[q]]) entries[q] = { binding: bd.b, resource: { buffer: resource.buffer, offset: 0, size: resource.size } };
            else entries[q] = { binding: bd.b, resource: { buffer: resource.buffer, offset: (resource.offset || 0) + (resource.dyn || 0), size: resource.size } };
          }
          bg = device.createBindGroup({ label: 'nvn draw group ' + g, layout: prec.layouts[g], entries });
        } catch (e) {
          stats.drawsSkipped++; stats.lastDrawError = 'createBindGroup: ' + e;
          if (stats.drawsSkipped <= 6) reportError('createBindGroup pipe ' + d.pipe + ' g' + g + ': ' + e);
          return;
        }
        stats.bgNew++;
        if (cacheable) {
          if (bgCache.size >= 24000) { bgCache.clear(); stats.bgClear = (stats.bgClear || 0) + 1; }
          bgCache.set(key, bg);
        }
      }
      bindGroups[g] = bg;
      groupDyns[g] = dyns || EMPTY_DYNS;
    }
    { const _n = performance.now(); _T.binds += _n - _ts; _ts = _n; }
    // vertex buffers
    const vbBufs = new Array(prec.vbs.length);
    for (const vb of (d.vb || [])) {
      if (vb.off + vb.len > bin.byteLength) { stats.drawsSkipped++; stats.lastDrawError = 'vb oob'; return; }
      const ck = (vb.off * 67108864 + vb.len) * 2;
      const hit = arenaDedupe.get(ck);
      if (hit) { vbBufs[vb.slot] = hit; if (hit.fromBlob) stats.vbDirect = (stats.vbDirect || 0) + 1; else stats.vbHits = (stats.vbHits || 0) + 1; continue; }
      const data = binU8(bin, vb.off, vb.len);
      let rec = null;
      if (arenaEnabled) {
        const off = arenaAlloc(ARENA_VB, data, vb.len, arenaRound(Math.max(4, vb.len), 4), 0);
        if (off >= 0) rec = { buf: arenaCur[ARENA_VB].buf, off, size: vb.len };
      }
      if (!rec) rec = { buf: makeBuffer(data, GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST, vb.len), off: 0, size: vb.len };
      arenaDedupe.set(ck, rec);
      vbBufs[vb.slot] = rec;
    }
    let ibuf = null;
    if (d.ib) {
      if (d.ib.off + d.ib.len > bin.byteLength) { stats.drawsSkipped++; stats.lastDrawError = 'ib oob'; return; }
      const ck = (d.ib.off * 67108864 + d.ib.len) * 2 + 1;
      ibuf = arenaDedupe.get(ck) || null;
      if (ibuf && ibuf.fromBlob) stats.ibDirect = (stats.ibDirect || 0) + 1;
      if (ibuf) stats.vbHits = (stats.vbHits || 0) + 1;
      if (!ibuf) {
        const data = binU8(bin, d.ib.off, d.ib.len);
        if (arenaEnabled) {
          const off = arenaAlloc(ARENA_VB, data, d.ib.len, arenaRound(Math.max(4, d.ib.len), 4), 0);
          if (off >= 0) ibuf = { buf: arenaCur[ARENA_VB].buf, off, size: d.ib.len };
        }
        if (!ibuf) ibuf = { buf: makeBuffer(data, GPUBufferUsage.INDEX | GPUBufferUsage.COPY_DST, d.ib.len), off: 0, size: d.ib.len };
        arenaDedupe.set(ck, ibuf);
      }
    }

    { const _n = performance.now(); _T.vbi += _n - _ts; _ts = _n; }
    endComputePass();
    if (prec.rt && dirtyMirrors.size) flushDirtyMirrors();
    // open/reuse render pass
    // Zero-target draws (storage-only fragment shaders) get their own render pass: one draw's storage output is often
    // sampled by the next draw, and WebGPU forbids a subresource being writable and read in the same pass scope.
    if (rt.length === 0 && !d.dp && pass) endPass();
    if (pass) {
      // Numeric render-pass signature compare (same targets/depth/resource-table mode) without building key strings.
      const zeroTarget = rt.length === 0 && !d.dp;
      let same = passSigRT === !!prec.rt;
      if (same) {
        const n = zeroTarget ? 1 : rt.length;
        if (passSigRt.length !== n) same = false;
        else {
          for (let i = 0; i < n; i++) {
            const t = zeroTarget ? null : rt[i];
            const p = passSigRt[i];
            if (!t) { if (p) { same = false; break; } }
            else if (!p || p[0] !== (t.id | 0) || p[1] !== (t.mip | 0) || p[2] !== (t.layer | 0)) { same = false; break; }
          }
        }
      }
      if (same) {
        const dp0 = d.dp;
        if (!dp0) { if (passSigDp) same = false; }
        else if (!passSigDp || passSigDp[0] !== (dp0.id | 0) || passSigDp[1] !== (dp0.mip | 0) || passSigDp[2] !== (dp0.layer | 0)) same = false;
      }
      if (!same) endPass();
    }
    if (!pass) {
      ensureEnc();
      const colorAttachments = [];
      const keys = [];
      if (rt.length === 0 && !d.dp) {
        const vp0 = d.vp, sc0 = d.sc;
        const dw = Math.max(vp0[0] + vp0[2], vp0[2], sc0[0] + sc0[2], sc0[2], 1);
        const dh = Math.max(vp0[1] + vp0[3], vp0[3], sc0[1] + sc0[3], sc0[3], 1);
        const dv = getDummyTargetView(dw, dh);
        if (!dv) { stats.drawsSkipped++; stats.lastDrawError = 'no dummy target'; return; }
        // The dummy color attachment is never written (pipeline write mask is 0) and its contents are never read.
        colorAttachments.push({ view: dv, loadOp: 'load', storeOp: 'discard', clearValue: { r: 0, g: 0, b: 0, a: 0 } });
        keys.push('dummy');
      }
      for (let i = 0; i < rt.length; i++) {
        const t = rt[i];
        if (!t) { colorAttachments.push(null); continue; }
        { const r0 = textures.get(t.id); if (r0) { r0.usedRT = (r0.usedRT || 0) + 1; r0.uniform = null; } }
        const key = vkey(t.id, t.mip, 1, t.layer, 1, '2d');
        const view = getView(t.id, t.mip, 1, t.layer, 1, '2d');
        if (!view) { stats.drawsSkipped++; stats.lastDrawError = 'no rt view'; return; }
        const pc = pendingClears.get(key);
        let loadOp = 'load', clearValue = { r: 0, g: 0, b: 0, a: 0 };
        if (pc && pc.kind === 'c') {
          pendingClears.delete(key);
          loadOp = 'clear';
          clearValue = { r: pc.r, g: pc.g, b: pc.b, a: pc.a };
        }
        colorAttachments.push({ view, loadOp, storeOp: 'store', clearValue });
        keys.push(key);
      }
      let depthStencilAttachment;
      let depthKey = '';
      if (d.dp) {
        depthKey = vkey(d.dp.id, d.dp.mip, 1, d.dp.layer, 1, '2d');
        const dview = getView(d.dp.id, d.dp.mip, 1, d.dp.layer, 1, '2d');
        if (!dview) { stats.drawsSkipped++; stats.lastDrawError = 'no depth view'; return; }
        const pc = pendingClears.get(depthKey);
        let dLoad = 'load', sLoad = 'load', dc = 1, sc = 0;
        if (pc && pc.kind === 'd') {
          pendingClears.delete(depthKey);
          if (pc.hd) { dLoad = 'clear'; dc = pc.depth; }
          if (pc.hs) { sLoad = 'clear'; sc = pc.stencil; }
        }
        const drec = textures.get(d.dp.id);
        if (drec) { drec.usedRT = (drec.usedRT || 0) + 1; drec.uniform = null; }
        depthStencilAttachment = makeDepthAttachment(dview, drec && drec.fmt, dLoad, dc, sLoad, sc);
      }
      const rpDesc = { colorAttachments };
      if (depthStencilAttachment) rpDesc.depthStencilAttachment = depthStencilAttachment;
      if (prec.rt && resourceTable) rpDesc.resourceTable = resourceTable;
      try {
        pass = enc.beginRenderPass(rpDesc);
      } catch (e) {
        reportError('beginRenderPass: ' + e);
        pass = null;
        stats.drawsSkipped++;
        return;
      }
      passKey = keys.join(',') + '|' + (depthKey || '-') + '|' + (prec.rt ? 'R' : 'N');
      passSigRT = !!prec.rt;
      passSigRt = (rt.length === 0 && !d.dp) ? [null] : rt.map((t) => (t ? [t.id | 0, t.mip | 0, t.layer | 0] : null));
      passSigDp = d.dp ? [d.dp.id | 0, d.dp.mip | 0, d.dp.layer | 0] : null;
      passViewKeys = new Set(keys);
      if (depthKey) passViewKeys.add(depthKey);
      passDepth = d.dp ? { id: d.dp.id | 0, mip: d.dp.mip | 0, layer: d.dp.layer | 0 } : null;
    }
    { const _n = performance.now(); _T.pass += _n - _ts; _ts = _n; }
    const vp = d.vp, sc = d.sc;
    try {
      if (passVp[0] !== vp[0] || passVp[1] !== vp[1] || passVp[2] !== vp[2] || passVp[3] !== vp[3] || passVp[4] !== vp[4] || passVp[5] !== vp[5]) {
        pass.setViewport(vp[0], vp[1], vp[2], vp[3], vp[4], vp[5]);
        passVp = vp;
      }
      if (passSc[0] !== sc[0] || passSc[1] !== sc[1] || passSc[2] !== sc[2] || passSc[3] !== sc[3]) {
        pass.setScissorRect(sc[0], sc[1], sc[2], sc[3]);
        passSc = sc;
      }
      if (passPipe !== prec.pipe) { pass.setPipeline(prec.pipe); passPipe = prec.pipe; }
      for (let g = 0; g < bindGroups.length; g++) {
        const bg = bindGroups[g], dyns = groupDyns[g];
        const prevDyns = passDyns[g];
        let same = passBgs[g] === bg && (dyns ? dyns.length : 0) === (prevDyns ? prevDyns.length : 0);
        if (same && dyns) {
          for (let q = 0; q < dyns.length; q++) if (dyns[q] !== prevDyns[q]) { same = false; break; }
        }
        if (same) continue;
        if (dyns && dyns.length) pass.setBindGroup(g, bg, dyns);
        else pass.setBindGroup(g, bg);
        passBgs[g] = bg;
        passDyns[g] = dyns ? dyns.slice() : null;
      }
      for (let slot = 0; slot < prec.vbs.length; slot++) {
        if (slot === prec.dummy) { pass.setVertexBuffer(slot, dummyVBuf); continue; }
        const vb = vbBufs[slot];
        if (!vb) { stats.drawsSkipped++; stats.lastDrawError = 'missing vb slot ' + slot; if (stats.drawsSkipped <= 6) reportError('draw pipe ' + d.pipe + ': missing vertex buffer slot ' + slot + ' (vbs=' + JSON.stringify(prec.vbs.map(v => v.stride)) + ')'); return; }
        pass.setVertexBuffer(slot, vb.buf, vb.off || 0, vb.size);
      }
      if (d.ib && ibuf) {
        pass.setIndexBuffer(ibuf.buf, d.ib.fmt, ibuf.off || 0, ibuf.size);
        pass.drawIndexed(d.dr.count, d.dr.inst, 0, d.dr.baseV, d.dr.firstInst);
      } else {
        pass.draw(d.dr.count, d.dr.inst, d.dr.first, d.dr.firstInst);
      }
      { const _n = performance.now(); _T.set += _n - _ts; _ts = _n; }
      stats.drawsDrawn = (stats.drawsDrawn || 0) + 1;
      for (const bd of (d.binds || [])) if (bd && bd.wr && bd.id !== undefined) {
        const id0 = bd.id | 0;
        if (bd.mir) { const m = storageMirrors.get(id0); if (m) { m.dirty = true; m.dirtyMips.add(bd.mip | 0); } }
        const r0 = textures.get(id0); if (r0) r0.uniform = null;
      }
      {
        const tk = rt[0] ? ('t' + rt[0].id) : (d.dp ? 'depth' : 'dummy'); stats.byTarget[tk] = (stats.byTarget[tk] || 0) + 1; stats.byPipe[d.pipe] = (stats.byPipe[d.pipe] || 0) + 1;
        const pk = 'p' + d.pipe + '>' + tk; stats.byPipeTarget[pk] = (stats.byPipeTarget[pk] || 0) + 1;
      }
      if (nxDebug.midSnaps && nxDebug.midSnaps.length) {
        const ss = nxDebug.midSnaps;
        for (let si = ss.length - 1; si >= 0; si--) {
          const sn = ss[si];
          if (sn.pipe !== d.pipe) continue;
          snapState.done[sn.tag] = (snapState.done[sn.tag] || 0) + 1;
          const occ = snapState.done[sn.tag];
          if (occ >= (sn.min || 1) && occ <= (sn.max || 3)) queueMidSnap(sn, occ);
          if (occ >= (sn.max || 3)) ss.splice(si, 1);
        }
      }
      if (stats.drawsDrawn === 1) log('C2 PRESENTER: first draw submitted (pipe ' + d.pipe + ', ' + (d.ib ? 'indexed ' : '') + d.dr.count + ' x' + d.dr.inst + ', target ' + (rt[0] ? rt[0].id : 'depth') + ')');
      if (stats.drawsDrawn <= 3) log('C2 PRESENTER: draw ' + stats.drawsDrawn + ' pipe ' + d.pipe + ' rt=' + JSON.stringify(rt) + ' vp=' + JSON.stringify(d.vp) + ' sc=' + JSON.stringify(d.sc));
    } catch (e) {
      stats.drawsSkipped++;
      stats.lastDrawError = 'draw: ' + e;
      if (stats.drawsSkipped <= 6) reportError('draw pipe ' + d.pipe + ' threw: ' + e);
    }
    { const _n = performance.now(); _T.post += _n - (_ts || _n); }
  }

  let batchTd = null;
  let batchCopyBuf = null;
  function decodeBatchText(msg) {
    if (msg.text) return msg.text;
    if (!msg.textOff || !msg.textLen) return '';
    // Ring-staged UTF-8 JSON: copy out of the shared wasm memory (TextDecoder rejects SharedArrayBuffer views), then decode.
    // Reuse the staging copy across frames (one ~0.8 MB allocation saved per batch).
    const wm = window.__nxWasmMemory;
    const src = new Uint8Array(wm.buffer, msg.textOff, msg.textLen);
    if (!batchCopyBuf || batchCopyBuf.length < src.length) batchCopyBuf = new Uint8Array(Math.max(src.length + 16384, 1 << 20));
    const copy = batchCopyBuf.subarray(0, src.length);
    copy.set(src);
    if (!batchTd) { try { batchTd = new TextDecoder('utf-8'); } catch (_) { batchTd = null; } }
    if (batchTd) return batchTd.decode(copy);
    let s = '';
    for (let i = 0; i < copy.length; i += 0x8000) s += String.fromCharCode.apply(null, copy.subarray(i, i + 0x8000));
    try { return decodeURIComponent(escape(s)); } catch (_) { return s; }
  }
  async function processBatch(msg) {
    const tbStart = performance.now();
    stats.batches++;
    curBatchGbufSync.clear();
    let cmds;
    if (msg.cmds) cmds = msg.cmds;
    else {
      const batchText = decodeBatchText(msg);
      cmds = batchText ? JSON.parse(batchText) : [];
    }
    const tbParsed = performance.now();
    let bin;
    if (msg.bin) bin = msg.bin;
    else if (msg.binLen > 0) {
      const wm = window.__nxWasmMemory;
      bin = new Uint8Array(wm.buffer, msg.binOff, msg.binLen);
    } else bin = new Uint8Array(0);
    let hasDrawVb = false, hasUpload = false;
    for (const cc of cmds) { if (cc.op === 'draw') { hasDrawVb = true; if (hasUpload) break; } else if (cc.op === 'upload' || cc.op === 'writetex') { hasUpload = true; if (hasDrawVb) break; } }
    curBlobRec = null;
    pendingBlobRecs = null;
    if (hasDrawVb) prepareBlobBuffer(cmds, bin);
    else if (hasUpload) {
      // No draws in this upload-only batch: release the slot's old blob buffer so it does not sit in VRAM unused.
      const old = blobRing[curArenaSlot]; if (old) { try { old.buf.destroy(); } catch (_) {} blobRing[curArenaSlot] = null; }
    }
    arenaReset(cmds, bin);
    if (pendingBlobRecs) {
      for (const [ck, rec] of pendingBlobRecs) arenaDedupe.set(ck, rec);
      pendingBlobRecs = null;
    }
    const tbArena = performance.now();
    // Register shader modules and kick off all new pipelines of this batch concurrently before running the ordered
    // command stream: scene loads create dozens of pipelines in one batch, which used to compile them strictly serially.
    let prepN = 0;
    {
      const tp0 = performance.now();
      pipeProf = { shader: 0, sync: 0, async: 0, n: 0 };
      pipeProfiling = true;
      let needPipe = false;
      for (const c of cmds) {
        if (c.op === 'shader') handleShader(c);
        else if (c.op === 'pipe' && !pipeIsLive(c.id)) needPipe = true;
        else if ((c.op === 'draw' || c.op === 'dispatch') && typeof c.pipe === 'number') {
          const rec = pipelines.get(c.pipe);
          if (rec && rec.evicted) needPipe = true;
        }
      }
      if (needPipe) {
        const started = new Set();
        const jobs = [];
        const queueBuild = (def, id) => {
          if (!def || started.has(id)) return;
          started.add(id);
          jobs.push(buildPipeline(def).catch((e) => {
            stats.pipeErrors++;
            reportError('pipeline ' + id + ' build: ' + ((e && e.stack) || e));
            pipelines.set(id, null);
          }));
        };
        for (const c of cmds) {
          if (c.op === 'pipe') {
            if (!pipeIsLive(c.id)) queueBuild(c, c.id);
          } else if (c.op === 'draw' || c.op === 'dispatch') {
            const id = c.pipe;
            if (typeof id !== 'number' || started.has(id)) continue;
            const rec = pipelines.get(id);
            if (rec && rec.evicted) queueBuild(rec.def, id);
          }
        }
        prepN = jobs.length;
        if (jobs.length) await Promise.all(jobs);
      }
      pipeProfiling = false;
      lastBatchTiming = { parse: tbParsed - tbStart, arena: tbArena - tbParsed, prep: performance.now() - tp0, prepN,
                          pipe: { shader: pipeProf.shader, sync: pipeProf.sync, async: pipeProf.async, n: pipeProf.n },
                          loop: 0, cmds: cmds.length, ops: {} };
    }
    const batchOps = lastBatchTiming.ops;
    const tbLoop0 = performance.now();
    for (const c of cmds) {
      stats.cmds++;
      stats.opCnt[c.op] = (stats.opCnt[c.op] || 0) + 1;
      const tCmd0 = performance.now();
      try {
        switch (c.op) {
          case 'shader': break;   // registered in the pre-pass above
          case 'samp': handleSamp(c); break;
          case 'tex': handleTex(c); break;
          case 'deltex': handleDelTex(c); break;
          case 'delbuf': handleDelBuf(c); break;
          case 'upload': handleUpload(c, bin); break;
          case 'clearc': handleColClear(c); break;
          case 'cleard': handleDepthClear(c); break;
          case 'copytex': handleCopyTex(c); break;
          case 'copytexrs': handleCopyTexRs(c); break;
          case 'dlss': handleDlss(c); break;
          case 'downsample': handleDownsample(c); break;
          case 'writetex': handleWriteTex(c, bin); break;
          case 'tableTex': if (!tableTexQuick(c)) await handleTableTex(c); break;
          case 'tableSmp': await handleTableSmp(c); break;
          case 'pipe': stats.pipeCmds = (stats.pipeCmds || 0) + 1; if (!stats.pipeCmdIds) stats.pipeCmdIds = []; if (stats.pipeCmdIds.length < 60) stats.pipeCmdIds.push(c.id + (c.kind === 'compute' ? 'c' : 'g')); if (!pipeIsLive(c.id)) await buildPipeline(c); break;
          case 'draw': handleDraw(c, bin); break;
          case 'dispatch': handleDispatch(c, bin); break;
          default: reportError('unknown cmd ' + c.op); break;
        }
      } catch (e) {
        reportError('cmd ' + c.op + ' threw: ' + ((e && e.stack) || e));
      }
      const tCmdMs = performance.now() - tCmd0;
      stats.opMs[c.op] = (stats.opMs[c.op] || 0) + tCmdMs;
      batchOps[c.op] = (batchOps[c.op] || 0) + tCmdMs;
    }
    lastBatchTiming.loop = performance.now() - tbLoop0;
    // Reclaim deleted textures whose resource-table slots still point at them, in one batched GPU wait.
    if (pendingSlotKills.size >= 96 || pendingSlotKillBytes >= 128 * 1048576) await flushSlotKills();
    // Trim the GPU pipeline cache down to its LRU bound after every batch so long sessions cannot accumulate PSOs.
    maybeEvictPipelines();
  }

  // ---- present / blit -----------------------------------------------------------------------------------
  function getPresentView(id) {
    const rec = textures.get(id);
    if (!rec) return null;
    rec.lastUse = presentFrame;
    if (!rec.tex) ensureTex(rec);
    if (!rec.tex) return null;
    const key = id + '|present';
    let v = views.get(key);
    if (v) return v;
    const d = { dimension: '2d', baseMipLevel: 0, mipLevelCount: 1, baseArrayLayer: 0, arrayLayerCount: 1 };
    if (/-srgb$/.test(rec.fmt)) d.format = rec.fmt.replace(/-srgb$/, '');
    try { v = rec.tex.createView(d); } catch (e) { reportError('present view ' + id + ': ' + e); return null; }
    views.set(key, v);
    return v;
  }

  async function present(msg) {
    const tPres0 = performance.now();
    stats.presents++;
    presentFrame++;
    if (msg.syncAddr) syncBlockAddr = msg.syncAddr >>> 0;
    applyForceTexels();
    // Texture idle eviction is driven by the C++ side (maybe_evict_idle_textures): it knows which textures are still in
    // the live texture pool and emits deltex, so the page never frees a resource-table target the game can still sample.
    // (nxDebug.jsEvictIdle keeps the old page-side scan available for debugging only.)
    if (nxDebug.jsEvictIdle && (presentFrame % 30) === 0) evictIdleTextures();
    if (stats.traceBuf && stats.traceBuf.length) {
      const runs = [];
      for (const sig of stats.traceBuf) {
        if (runs.length && runs[runs.length - 1][0] === sig) runs[runs.length - 1][1]++;
        else runs.push([sig, 1]);
      }
      const pipesSeen = new Set(stats.traceBuf.map(s => s.split('>')[0]));
      let deps = '';
      for (const p of pipesSeen) { const dp = stats.pipeDeps[p]; if (dp) deps += ' p' + p + '{s:' + Object.keys(dp.s).join(',') + '}'; }
      log('C2 TRACE n=' + stats.traceBuf.length + ': ' + runs.map(r => r[0] + (r[1] > 1 ? ('x' + r[1]) : '')).join(' '));
      log('C2 TRACEDEPS:' + deps);
      stats.traceBuf.length = 0;
    }
    submitEnc();
    flushPendingClears();
    let texView = null;
    if (msg.id) texView = getPresentView(msg.id);
    const tG0 = performance.now();
    const view = ctx.getCurrentTexture().createView();
    stats.getTexMs += performance.now() - tG0;
    const e = device.createCommandEncoder();
    const p = e.beginRenderPass({
      colorAttachments: [{ view, loadOp: 'clear', storeOp: 'store', clearValue: { r: 0, g: 0, b: 0, a: 1 } }],
    });
    if (texView) {
      let u0 = 0, v0 = 0, u1 = 1, v1 = 1;
      if (msg.cw > 0 && msg.ch > 0) {
        const tw = msg.w || textures.get(msg.id)?.w || 1, th = msg.h || textures.get(msg.id)?.h || 1;
        u0 = Math.max(0, Math.min(1, (msg.cx || 0) / tw)); v0 = Math.max(0, Math.min(1, (msg.cy || 0) / th));
        u1 = Math.max(0, Math.min(1, ((msg.cx || 0) + msg.cw) / tw)); v1 = Math.max(0, Math.min(1, ((msg.cy || 0) + msg.ch) / th));
      }
      device.queue.writeBuffer(blitRectBuf, 0, new Float32Array([u0, v0, u1, v1]));
      if (!stats.blitLogged) { stats.blitLogged = true; log('C2 PRESENTER: blit rect ' + [u0, v0, u1, v1].map(v => v.toFixed(4)).join(',') + ' tex=' + msg.id + ' ' + msg.w + 'x' + msg.h + ' crop=' + [msg.cx, msg.cy, msg.cw, msg.ch].join(',')); }
      const bg = device.createBindGroup({
        layout: blitPipeline.getBindGroupLayout(0),
        entries: [{ binding: 0, resource: texView }, { binding: 1, resource: blitSampler }, { binding: 2, resource: { buffer: blitRectBuf } }],
      });
      p.setPipeline(blitPipeline);
      p.setBindGroup(0, bg);
      p.draw(3, 1, 0, 0);
      stats.presentsDrawn++;
      if (stats.presentsDrawn === 1) log('C2 PRESENTER: first game texture blitted to canvas (texture ' + msg.id + ', presents=' + stats.presents + ', drawsDrawn=' + (stats.drawsDrawn || 0) + ', uploads=' + stats.uploads + ')');
    }
    p.end();
    { const tS0 = performance.now(); device.queue.submit([e.finish()]); stats.presSubMs += performance.now() - tS0; }
    if (stats.presents === 1 || stats.presents === 2) {
      if (texView) log('C2 PRESENTER: first frame presented (texture ' + msg.id + ', ' + msg.w + 'x' + msg.h + ')');
      else log('C2 PRESENTER: first frame presented (no game texture; black)');
    }
    if (stats.presents <= 12 || stats.presents % 30 === 0) {
      const topPipes = Object.entries(stats.byPipe).sort((a, b) => b[1] - a[1]).slice(0, 8).map(([id, n]) => {
        const pr = pipelines.get(+id);
        return id + ':' + n + (pr && pr.vs ? ('(' + pr.vs.slice(0, 4) + '/' + pr.fs.slice(0, 4) + ')') : '');
      }).join(' ');
      const missTop = stats.missPipe ? Object.fromEntries(Array.from(stats.missPipe.entries()).sort((a, b) => b[1] - a[1]).slice(0, 6)) : null;
      const sn = stats.logSnap;
      let winStr = '';
      if (sn) {
        const dp = Math.max(1, stats.presents - sn.p);
        const dt = (performance.now() - sn.t) / 1000;
        const pf = (v) => (v / dp).toFixed(1);
        const snT = sn.dT || { binds: 0, vbi: 0, pass: 0, set: 0, post: 0 };
        const dTstr = ' dT[b:' + ((stats.dT.binds - snT.binds) / dp).toFixed(1) + ',v:' + ((stats.dT.vbi - snT.vbi) / dp).toFixed(1) +
          ',p:' + ((stats.dT.pass - snT.pass) / dp).toFixed(1) + ',s:' + ((stats.dT.set - snT.set) / dp).toFixed(1) +
          ',e:' + ((stats.dT.post - snT.post) / dp).toFixed(1) + ']';
        let opTop = '';
        if (stats.opMs) {
          const dOps = [];
          for (const k in stats.opMs) {
            const v = (stats.opMs[k] - ((sn.opMs && sn.opMs[k]) || 0)) / dp;
            if (v >= 0.15) dOps.push([k, v, ((stats.opCnt[k] || 0) - ((sn.opCnt && sn.opCnt[k]) || 0)) / dp]);
          }
          dOps.sort((a, b) => b[1] - a[1]);
          opTop = ' opTop=' + dOps.slice(0, 7).map(e => e[0] + ':' + e[1].toFixed(1) + '/' + e[2].toFixed(0)).join(',');
        }
        const snQ = (k) => ((stats[k] || 0) - (sn[k] || 0)) / dp;
        winStr = ' win=' + (dp / dt).toFixed(1) + 'fps b/f' + pf(stats.batches - sn.batches) +
          ' q[b' + snQ('qBatchMs').toFixed(1) + ',p' + snQ('qPresMs').toFixed(1) + '] prT' + snQ('presMs').toFixed(1) + ' gt' + snQ('getTexMs').toFixed(1) + ' ps' + snQ('presSubMs').toFixed(1) +
          ' aw/f' + snQ('arenaWaitMs').toFixed(1) +
          ' js/f' + pf(stats.pbMs - sn.pbMs) + ' sub/f' + pf(stats.subMs - sn.subMs) + ' gpu/f' + pf(stats.gpuMs - sn.gpuMs) +
          ' gpuA/f' + (((stats.gpuActMs || 0) - (sn.gpuActMs || 0)) / dp).toFixed(1) +
          ' cmds/f' + pf(stats.cmds - sn.cmds) + ' buf/f' + pf(stats.bufNew - sn.bufNew) + ' bg/f' + pf(stats.bgNew - sn.bgNew) +
          ' hit/f' + pf((stats.bgHit || 0) - (sn.bgHit || 0)) + ' clr' + ((stats.bgClear || 0) - (sn.bgClear || 0)) +
          ' upKB/f' + (((stats.arenaUpBytes || 0) - (sn.arenaUpBytes || 0)) / dp / 1024).toFixed(0) +
          ' mirMB/f' + (((stats.mirrorCopyBytes || 0) - (sn.mirrorCopyBytes || 0)) / dp / 1048576).toFixed(1) + dTstr + opTop;
      }
      stats.logSnap = { p: stats.presents, t: performance.now(), batches: stats.batches, pbMs: stats.pbMs, subMs: stats.subMs, gpuMs: stats.gpuMs,
                        cmds: stats.cmds, bufNew: stats.bufNew, bgNew: stats.bgNew, arenaUpBytes: stats.arenaUpBytes || 0, mirrorCopyBytes: stats.mirrorCopyBytes || 0,
                        bgHit: stats.bgHit || 0, bgClear: stats.bgClear || 0, gpuActMs: stats.gpuActMs || 0,
                        opMs: Object.assign({}, stats.opMs), opCnt: Object.assign({}, stats.opCnt),
                        dT: Object.assign({}, stats.dT), qBatchMs: stats.qBatchMs, qPresMs: stats.qPresMs, presMs: stats.presMs,
                        getTexMs: stats.getTexMs, presSubMs: stats.presSubMs, arenaWaitMs: stats.arenaWaitMs || 0 };
      stats.lastWin = '#' + stats.presents + ' t=' + Math.round(performance.now()) + winStr;
      log('C2 PRESENTER: present #' + stats.presents + ' t=' + Math.round(performance.now()) + ' tex=' + msg.id + ' draws=' + (stats.drawsDrawn | 0) + '/' + stats.draws +
          ' miss=' + JSON.stringify(missTop) + ' cdmis=' + (stats.computeDrawMismatch || 0) + ' pdup=' + (stats.pipeDup || 0) + ' pcmd=' + (stats.pipeCmds || 0) + '=' + (stats.pipeCmdIds || []).join(',') + ' have=' + Array.from(pipelines.keys()).filter(k => pipelines.get(k)).length + ' null=' + Array.from(pipelines.keys()).filter(k => !pipelines.get(k)).join(',') +
          ' disp=' + (stats.dispatchDrawn | 0) + '/' + (stats.dispatchDrawn || 0) + '/' + (stats.dispSkipped || 0) +
          ' skipped=' + stats.drawsSkipped + ' pipes=' + stats.pipes + ' pipeErr=' + stats.pipeErrors +
          ' uploads=' + stats.uploads + ' (' + (stats.uploadBytes >> 20) + 'MB) errors=' + stats.errors +
          ' perf=' + (stats.batches ? ('b' + stats.batches + ' js' + (stats.pbMs / stats.batches).toFixed(1) + ' sub' + (stats.subMs / stats.batches).toFixed(1) +
                      ' gpu' + (stats.gpuMs / stats.batches).toFixed(1) + ' maxjs' + stats.maxPbMs.toFixed(0) + ' maxgpu' + stats.maxGpuMs.toFixed(0) +
                      ' buf' + stats.bufNew + ' bg' + stats.bgNew) : '-') + winStr +
          ' targets=' + JSON.stringify(stats.byTarget) + ' top=' + topPipes + ' lastErr=' + stats.lastDrawError.slice(0, 100));
    }
    stats.presMs += performance.now() - tPres0;
    window.__nxPresenter.presents = stats.presents;
  }

  // ---- WebGPU init --------------------------------------------------------------------------------------
  function initTaau() {
    try {
      const mod = device.createShaderModule({ label: 'nvn taau', code: TAAU_WGSL });
      taauBgl = device.createBindGroupLayout({ label: 'nvn taau bgl', entries: [
        { binding: 0, visibility: GPUShaderStage.COMPUTE, buffer: { type: 'uniform' } },
        { binding: 1, visibility: GPUShaderStage.COMPUTE, texture: { sampleType: 'unfilterable-float', viewDimension: '2d' } },
        { binding: 2, visibility: GPUShaderStage.COMPUTE, texture: { sampleType: 'float', viewDimension: '2d' } },
        { binding: 3, visibility: GPUShaderStage.COMPUTE, sampler: { type: 'filtering' } },
        { binding: 4, visibility: GPUShaderStage.COMPUTE, texture: { sampleType: 'unfilterable-float', viewDimension: '2d' } },
        { binding: 5, visibility: GPUShaderStage.COMPUTE, texture: { sampleType: 'unfilterable-float', viewDimension: '2d' } },
        { binding: 6, visibility: GPUShaderStage.COMPUTE, texture: { sampleType: 'unfilterable-float', viewDimension: '2d' } },
        { binding: 7, visibility: GPUShaderStage.COMPUTE, storageTexture: { access: 'write-only', format: 'rgba16float', viewDimension: '2d' } },
      ] });
      taauLayout = device.createPipelineLayout({ label: 'nvn taau layout', bindGroupLayouts: [taauBgl] });
      taauPipe = device.createComputePipeline({ label: 'nvn taau', layout: taauLayout, compute: { module: mod, entryPoint: 'main' } });
      taauUniform = device.createBuffer({ label: 'nvn taau push', size: 112, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
      taauSampler = device.createSampler({ label: 'nvn taau hist sampler', magFilter: 'linear', minFilter: 'linear', addressModeU: 'clamp-to-edge', addressModeV: 'clamp-to-edge', addressModeW: 'clamp-to-edge' });
      const zt = device.createTexture({ label: 'nvn taau zero', size: { width: 1, height: 1, depthOrArrayLayers: 1 }, format: 'rgba16float',
        mipLevelCount: 1, sampleCount: 1, dimension: '2d', usage: GPUTextureUsage.TEXTURE_BINDING });
      taauZeroView = zt.createView({ dimension: '2d', baseMipLevel: 0, mipLevelCount: 1, baseArrayLayer: 0, arrayLayerCount: 1 });
      stats.taauReady = true;
    } catch (e) {
      taauPipe = null;
      reportError('taau init: ' + e);
    }
  }

  async function init() {
    if (!navigator.gpu) { log('C2 PRESENTER: navigator.gpu unavailable'); return; }
    const adapter = await navigator.gpu.requestAdapter({ powerPreference: 'high-performance' });
    if (!adapter) { log('C2 PRESENTER: no WebGPU adapter'); return; }
    try {
      const ai = adapter.info || {};
      log('C2 PRESENTER: adapter ' + (ai.vendor || '?') + ' / ' + (ai.architecture || '?') + (ai.description ? (' / ' + ai.description) : '') + (adapter.isFallbackAdapter ? ' (fallback)' : ''));
    } catch (_) {}
    log('C2 PRESENTER: adapter features: ' + Array.from(adapter.features).sort().join(','));
    const wantFeatures = ['texture-compression-bc', 'texture-compression-bc-sliced-3d', 'float32-filterable', 'depth32float-stencil8', 'rg11b10ufloat-renderable', 'bgra8unorm-storage', 'chromium-experimental-sampling-resource-table', 'subgroups', 'primitive-index'];
    const requiredFeatures = wantFeatures.filter((f) => adapter.features.has(f));
    const limNames = ['maxTextureDimension2D', 'maxTextureArrayLayers', 'maxBindGroups', 'maxBindingsPerBindGroup',
      'maxUniformBuffersPerShaderStage', 'maxUniformBufferBindingSize', 'maxStorageBuffersPerShaderStage', 'maxStorageBufferBindingSize',
      'maxSampledTexturesPerShaderStage', 'maxSamplerTexturesPerShaderStage', 'maxSamplersPerShaderStage', 'maxStorageTexturesPerShaderStage',
      'maxColorAttachments', 'maxColorAttachmentBytesPerSample', 'maxVertexBuffers', 'maxVertexAttributes', 'maxBufferSize',
      'maxComputeWorkgroupStorageSize', 'maxComputeInvocationsPerWorkgroup', 'maxComputeWorkgroupSizeX', 'maxComputeWorkgroupSizeY',
      'maxComputeWorkgroupSizeZ', 'maxComputeWorkgroupsPerDimension',
      'maxInterStageShaderVariables', 'maxInterStageShaderComponents',
      'maxDynamicUniformBuffersPerPipelineLayout', 'maxDynamicStorageBuffersPerPipelineLayout'];
    const requiredLimits = {};
    for (const n of limNames) if (adapter.limits[n] !== undefined) requiredLimits[n] = adapter.limits[n];
    device = await adapter.requestDevice({ label: 'nxrt-presenter', requiredFeatures, requiredLimits });
    dynUniformBudget = Math.min(10, device.limits.maxDynamicUniformBuffersPerPipelineLayout || 0);
    dynStorageBudget = Math.min(8, device.limits.maxDynamicStorageBuffersPerPipelineLayout || 0);
    device.addEventListener('uncapturederror', (e) => {
      const msg = (e.error && e.error.message) || String(e.error);
      stats.errors++;
      stats.lastError = msg;
      if (stats.errors <= 16) log('C2 PRESENTER: WebGPU uncaptured: ' + msg);
    });
    device.lost.then((info) => log('C2 PRESENTER: device lost: ' + (info && info.message)));
    canvasFormat = navigator.gpu.getPreferredCanvasFormat();
    canvas.width = 1280;
    canvas.height = 720;
    ctx = canvas.getContext('webgpu');
    ctx.configure({ device, format: canvasFormat, alphaMode: 'opaque' });
    const blitModule = device.createShaderModule({ label: 'nxrt blit', code: BLIT_WGSL });
    blitPipeline = device.createRenderPipeline({
      label: 'nxrt blit pipeline',
      layout: 'auto',
      vertex: { module: blitModule, entryPoint: 'vs' },
      fragment: { module: blitModule, entryPoint: 'fs', targets: [{ format: canvasFormat }] },
      primitive: { topology: 'triangle-list' },
    });
    blitSampler = device.createSampler({ label: 'nxrt blit sampler', magFilter: 'linear', minFilter: 'linear', addressModeU: 'clamp-to-edge', addressModeV: 'clamp-to-edge' });
    blitRectBuf = device.createBuffer({ label: 'nxrt blit rect', size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    device.queue.writeBuffer(blitRectBuf, 0, new Float32Array([0, 0, 1, 1]));
    initTaau();
    initShared();
    if (requiredFeatures.includes('chromium-experimental-sampling-resource-table')) {
      try { resourceTable = device.createResourceTable({ size: 65536, label: 'nvn pools' }); } catch (e) { log('C2 PRESENTER: createResourceTable failed: ' + e); }
    }
    stats.ready = true;
    log(`C2 PRESENTER: WebGPU ready (canvas 1280x720, format ${canvasFormat}, features=${requiredFeatures.join(',')}, uniformBufs=${device.limits.maxUniformBuffersPerShaderStage}, storageBufs=${device.limits.maxStorageBuffersPerShaderStage}, sampledTex=${device.limits.maxSampledTexturesPerShaderStage})`);
  }

  // ---- debugging helpers (only used via DevTools; no cost unless called) -------------------------------------------
  function __nxFmtBpp(fmt) {
    if (/^bc1|^bc4/.test(fmt)) return 0.5;
    if (/^bc2|^bc3|^bc5|^bc6|^bc7/.test(fmt)) return 1;
    if (/^rgba32/.test(fmt)) return 16;
    if (/^rg32|^rgba16/.test(fmt)) return 8;
    if (/^rg16/.test(fmt)) return 4;
    if (/^r32|^rg11b10|^rgb10a2|^rgba8|^bgra8/.test(fmt)) return 4;
    if (/^depth32|^d32|^depth24/.test(fmt)) return 4;
    if (/^depth16|^r16|^rg8/.test(fmt)) return 2;
    if (/^r8/.test(fmt)) return 1;
    return 4;
  }
  window.__nxMemStats = () => {
    let texLive = 0, texAlloc = 0, texFreed = 0, texEvicted = 0, fullLive = 0, mipBytes = 0, mirrorBytes = 0, depthMirrorBytes = 0, storageMirrorBytes = 0;
    const tf = (bpp, w, h, layers, mips) => bpp * w * h * Math.max(1, layers) * (mips > 1 ? 4 / 3 : 1);
    for (const rec of textures.values()) {
      const b = tf(__nxFmtBpp(rec.fmt), rec.w, rec.h, rec.dim === '3d' ? rec.d : rec.layers, rec.mips);
      texAlloc += b;
      if (rec.tex) { texLive += b; if (rec.full) fullLive += b; else if (rec.mips > 1) mipBytes += b; }
      else texEvicted += b;
    }
    for (const m of mirrors.values()) mirrorBytes += tf(__nxFmtBpp(m.fmt || 'rgba8unorm'), m.w || 1, m.h || 1, m.layers || 1, m.mips || 1);
    for (const m of depthMirrors.values()) depthMirrorBytes += tf(4, m.w || 1, m.h || 1, m.layers || 1, m.mips || 1);
    for (const [id, m] of storageMirrors) { const rec = textures.get(id); if (rec) storageMirrorBytes += tf(__nxFmtBpp(m.fmt || 'rgba16float'), rec.w, rec.h, rec.dim === '3d' ? rec.d : rec.layers, m.mips || rec.mips); }
    let gbufBytes = 0, gbufN = 0, gbufSlabBytes = 0;
    for (const r of gbufs.values()) { gbufBytes += r.cap; gbufN++; }
    let gbufFreeBytes = 0;
    for (const s of gbufSlabs) { gbufSlabBytes += s.cap; for (const fr of s.free) gbufFreeBytes += fr.cap; }
    let rsBytes = 0; for (const s of readSnapshots.values()) rsBytes += __nxFmtBpp(s.fmt) * s.w * s.h;
    let dtBytes = 0; for (const d of dummyTargets.values()) dtBytes += (d.w || 0) * (d.h || 0) * 4;
    let thBytes = 0; for (const st of taauHist.values()) thBytes += st.w * st.h * 8 * 2;
    const MB = (v) => +(v / 1048576).toFixed(1);
    return {
      texCount: textures.size, texLiveCount: Array.from(textures.values()).filter(r => !!r.tex).length, texEvictedCount: Array.from(textures.values()).filter(r => !r.tex).length,
      texLiveMB: MB(texLive), fullLiveMB: MB(fullLive), sampledMipMB: MB(mipBytes), texAllocMB: MB(texAlloc), texEvictedMB: MB(texEvicted),
      mirrorsLive: mirrors.size, mirrorMB: MB(mirrorBytes), depthMirrorMB: MB(depthMirrorBytes), storageMirrorMB: MB(storageMirrorBytes), storageMirrorsLive: storageMirrors.size,
      readSnapshotMB: MB(rsBytes), readSnapshotCount: readSnapshots.size, dummyTargetMB: MB(dtBytes), dummyTargetCount: dummyTargets.size,
      taauHistMB: MB(thBytes), taauHistCount: taauHist.size,
      gbufN, gbufMB: MB(gbufBytes), gbufSlabMB: MB(gbufSlabBytes), gbufSlabs: gbufSlabs.length, gbufDedicated: stats.gbufDedicated || 0, gbufSlabFreeMB: MB(gbufFreeBytes),
      gbufEvicted: stats.gbufEvicted || 0, gbufEvictedMB: +(stats.gbufEvictedMB || 0).toFixed(1), tableSlots: tableSlotKeys.size, pendingSlotKills: pendingSlotKills.size, pendingSlotKillMB: MB(pendingSlotKillBytes),
      blobRingMB: MB(blobRing.reduce((s, r) => s + (r ? r.cap : 0), 0)),
      arenaMB: MB(arenaCur.reduce((s, a) => s + a.cap, 0)),
      slotKills: stats.slotKills || 0, slotKillMB: +(stats.slotKillMB || 0).toFixed(1),
      evicted: stats.evicted || 0, remat: stats.texRemat || 0, reused: stats.texReused || 0, deltex: stats.deltex || 0,
      presets: { win: stats.lastWin || null, jsMsFrame: stats.lastJsFrame || null, gpuActMsFrame: stats.lastGpuActFrame || null },
    };
  };
  window.__nxMemTop = (n = 25) => {
    const tf = (bpp, w, h, layers, mips) => bpp * w * h * Math.max(1, layers) * (mips > 1 ? 4 / 3 : 1);
    const list = [], mirrorList = [];
    for (const [id, rec] of textures) {
      const bytes = tf(__nxFmtBpp(rec.fmt), rec.w, rec.h, rec.dim === '3d' ? rec.d : rec.layers, rec.mips);
      const m = mirrors.get(id);
      const mb = m ? tf(__nxFmtBpp(m.fmt || 'rgba8unorm'), m.w, m.h, m.layers, m.mips) : 0;
      list.push({ id, w: rec.w, h: rec.h, fmt: rec.fmt, mips: rec.mips, layers: rec.dim === '3d' ? rec.d : rec.layers,
        full: rec.full, live: !!rec.tex, MB: +(bytes / 1048576).toFixed(1), age: presentFrame - (rec.lastUse || 0),
        rt: rec.usedRT || 0, st: rec.usedStorage || 0, mMB: +(mb / 1048576).toFixed(1),
        mAge: m ? presentFrame - (m.lastUse || 0) : -1, mCp: m ? (m.cpCount || 0) : 0,
        wc: rec.usedColClear || 0, wd: rec.usedDepthClear || 0, cps: rec.usedCopySrc || 0, cpd: rec.usedCopyDst || 0 });
      if (m) mirrorList.push({ id, w: m.w, h: m.h, fmt: m.fmt, mips: m.mips, layers: m.layers, MB: +(mb / 1048576).toFixed(1),
        age: presentFrame - (m.lastUse || 0), texLive: !!rec.tex, rt: rec.usedRT || 0, cp: m.cpCount || 0,
        cpMB: +((m.copyBytes || 0) / 1048576).toFixed(1), skip: m.skipCount || 0,
        wc: rec.usedColClear || 0, wd: rec.usedDepthClear || 0, cps: rec.usedCopySrc || 0, cpd: rec.usedCopyDst || 0 });
    }
    list.sort((a, b) => b.MB - a.MB); mirrorList.sort((a, b) => b.MB - a.MB);
    const sum = (a) => +a.reduce((s, x) => s + x.MB, 0).toFixed(1);
    return { frame: presentFrame, totalTexMB: sum(list), totalMirrorMB: sum(mirrorList), topTex: list.slice(0, n), topMirrors: mirrorList.slice(0, n) };
  };
  window.__nxTexInfo = (id) => { const r = textures.get(id | 0); return r ? { id: r.id || (id | 0), w: r.w, h: r.h, fmt: r.fmt, dim: r.dim, layers: r.layers, mips: r.mips, full: r.full, gen: r.gen } : null; };
  window.__nxTexList = () => Array.from(textures.entries()).map(([id, r]) => ({ id, w: r.w, h: r.h, fmt: r.fmt, dim: r.dim, layers: r.layers, mips: r.mips, full: r.full }));
  function __nxHalfToF32(h) {
    const s = (h & 0x8000) ? -1 : 1, e = (h >> 10) & 0x1f, m = h & 0x3ff;
    if (e === 0) return s * m * Math.pow(2, -24);
    if (e === 31) return m ? NaN : s * Infinity;
    return s * (1 + m / 1024) * Math.pow(2, e - 15);
  }
  function __nxUfloat11(v) {
    const e = (v >> 6) & 0x1f, m = v & 0x3f;
    if (e === 0) return (m / 64) * Math.pow(2, -14);
    if (e === 31) return m ? NaN : Infinity;
    return (1 + m / 64) * Math.pow(2, e - 15);
  }
  function __nxUfloat10(v) {
    const e = (v >> 5) & 0x1f, m = v & 0x1f;
    if (e === 0) return (m / 32) * Math.pow(2, -14);
    if (e === 31) return m ? NaN : Infinity;
    return (1 + m / 32) * Math.pow(2, e - 15);
  }
  function texFmtInfo(fmt) {
    if (/^(rgba8|bgra8)/.test(fmt)) return { kind: '8x4', bpp: 4 };
    if (/^rgba16float/.test(fmt)) return { kind: 'f16x4', bpp: 8 };
    if (/^rg16float/.test(fmt)) return { kind: 'f16x2', bpp: 4 };
    if (/^r16float/.test(fmt)) return { kind: 'f16x1', bpp: 2 };
    if (/^rg11b10ufloat/.test(fmt)) return { kind: 'r11', bpp: 4 };
    if (/^rgba32float/.test(fmt)) return { kind: 'f32x4', bpp: 16 };
    if (/^rg32float/.test(fmt)) return { kind: 'f32x2', bpp: 8 };
    if (/^r32float/.test(fmt)) return { kind: 'f32x1', bpp: 4 };
    if (/^rg8/.test(fmt)) return { kind: '8x2', bpp: 2 };
    if (/^r8/.test(fmt)) return { kind: '8x1', bpp: 1 };
    return null;
  }
  function statsFromBytes(src, bpr, w, h, kind) {
    const dv = new DataView(src.buffer, src.byteOffset, src.byteLength);
    const mn = [Infinity, Infinity, Infinity, Infinity], mx = [-Infinity, -Infinity, -Infinity, -Infinity], sum = [0, 0, 0, 0];
    let nz = 0, n = 0, nans = 0;
    const sx = Math.max(1, Math.floor(w / 160)), sy = Math.max(1, Math.floor(h / 90));
    const bpp = kind === '8x4' ? 4 : kind === 'f16x4' ? 8 : kind === 'f16x2' ? 4 : kind === 'f16x1' ? 2 : kind === 'r11' ? 4 : kind === 'f32x4' ? 16 : kind === 'f32x2' ? 8 : kind === 'f32x1' ? 4 : kind === '8x2' ? 2 : 1;
    for (let y = 0; y < h; y += sy) {
      const row = y * bpr;
      for (let x = 0; x < w; x += sx) {
        const p = row + x * bpp;
        let v0 = 0, v1 = 0, v2 = 0, v3 = 1;
        if (kind === '8x4') { v0 = src[p] / 255; v1 = src[p + 1] / 255; v2 = src[p + 2] / 255; v3 = src[p + 3] / 255; }
        else if (kind === 'f16x4') { v0 = __nxHalfToF32(dv.getUint16(p, true)); v1 = __nxHalfToF32(dv.getUint16(p + 2, true)); v2 = __nxHalfToF32(dv.getUint16(p + 4, true)); v3 = __nxHalfToF32(dv.getUint16(p + 6, true)); }
        else if (kind === 'f16x2') { v0 = __nxHalfToF32(dv.getUint16(p, true)); v1 = __nxHalfToF32(dv.getUint16(p + 2, true)); v2 = 0; v3 = 0; }
        else if (kind === 'f16x1') { v0 = __nxHalfToF32(dv.getUint16(p, true)); v1 = v0; v2 = v0; v3 = 0; }
        else if (kind === 'r11') { const v = dv.getUint32(p, true); v0 = __nxUfloat11(v & 0x7ff); v1 = __nxUfloat11((v >> 11) & 0x7ff); v2 = __nxUfloat10((v >> 22) & 0x3ff); v3 = 1; }
        else if (kind === 'f32x4') { v0 = dv.getFloat32(p, true); v1 = dv.getFloat32(p + 4, true); v2 = dv.getFloat32(p + 8, true); v3 = dv.getFloat32(p + 12, true); }
        else if (kind === 'f32x2') { v0 = dv.getFloat32(p, true); v1 = dv.getFloat32(p + 4, true); v2 = 0; v3 = 0; }
        else if (kind === 'f32x1') { v0 = dv.getFloat32(p, true); v1 = v0; v2 = v0; v3 = 0; }
        else if (kind === '8x2') { v0 = src[p] / 255; v1 = src[p + 1] / 255; v2 = 0; v3 = 0; }
        else { v0 = v1 = v2 = src[p] / 255; v3 = 0; }
        const arr = [v0, v1, v2, v3];
        let any = false;
        for (let c = 0; c < 4; c++) {
          const q = arr[c];
          if (Number.isNaN(q)) { nans++; any = true; continue; }
          if (q < mn[c]) mn[c] = q;
          if (q > mx[c]) mx[c] = q;
          sum[c] += q;
          if (q !== 0) any = true;
        }
        if (any) nz++;
        n++;
      }
    }
    const rnd = (v) => Math.round(v * 10000) / 10000;
    return { w, h, n, nz, nans, min: mn.map(rnd), max: mx.map(rnd), mean: sum.map((v) => rnd(v / Math.max(1, n))) };
  }
  function f32ToHalf(val) {
    const f = new Float32Array(1); f[0] = val; const x = new Uint32Array(f.buffer)[0];
    const sign = (x >>> 16) & 0x8000, exp = (x >>> 23) & 0xff; let mant = x & 0x7fffff;
    if (exp === 0xff) return sign | 0x7c00 | (mant ? 0x200 : 0);
    const e = exp - 127 + 15;
    if (e >= 31) return sign | 0x7c00;
    if (e <= 0) { if (e < -10) return sign; mant = (mant | 0x800000) >> (1 - e); return sign | ((mant + 0x1000) >> 13); }
    return sign | (e << 10) | ((mant + 0x1000) >> 13);
  }
  function applyForceTexels() {
    const list = nxDebug.forceTexel;
    if (!list || !list.length) return;
    for (const ft of list) {
      const rec = textures.get(ft.id | 0);
      if (!rec) continue;
      rec.lastUse = presentFrame;
      if (!ensureTex(rec)) continue;
      const vals = ft.vals || [ft.v || 0];
      let data;
      if (/^r16float/.test(rec.fmt)) { const u = new Uint16Array(vals.length); for (let i = 0; i < vals.length; i++) u[i] = f32ToHalf(vals[i] || 0); data = u; }
      else if (/^rgba16float/.test(rec.fmt)) { const u = new Uint16Array(4); for (let i = 0; i < 4; i++) u[i] = f32ToHalf(vals[i] || 0); data = u; }
      else if (/^rg16float/.test(rec.fmt)) { const u = new Uint16Array(2); for (let i = 0; i < 2; i++) u[i] = f32ToHalf(vals[i] || 0); data = u; }
      else continue;
      try {
        device.queue.writeTexture({ texture: rec.tex, mipLevel: ft.mip || 0, origin: { x: ft.x || 0, y: ft.y || 0, z: 0 } }, data, {}, { width: 1, height: 1, depthOrArrayLayers: 1 });
      } catch (e) { reportError('forceTexel ' + ft.id + ': ' + e); }
    }
  }
  window.__nxStatTex = async (id, mip) => {
    const rec = textures.get(id | 0);
    if (!rec) return 'ERR no texture ' + id;
    if (!ensureTex(rec)) return 'ERR remat texture ' + id;
    rec.lastUse = presentFrame;
    mip = mip | 0;
    const fi = texFmtInfo(rec.fmt);
    if (!fi) return 'ERR unsupported format ' + rec.fmt;
    const w = Math.max(1, rec.w >> mip), h = Math.max(1, rec.h >> mip);
    const bpr = Math.ceil(w * fi.bpp / 256) * 256, size = bpr * h;
    let buf = null;
    try {
      await device.queue.onSubmittedWorkDone();
      buf = device.createBuffer({ size, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
      const e = device.createCommandEncoder();
      e.copyTextureToBuffer({ texture: rec.tex, mipLevel: mip, origin: { x: 0, y: 0, z: 0 } }, { buffer: buf, bytesPerRow: bpr, rowsPerImage: h }, { width: w, height: h, depthOrArrayLayers: 1 });
      device.queue.submit([e.finish()]);
      await buf.mapAsync(GPUMapMode.READ);
      const src = new Uint8Array(buf.getMappedRange());
      const res = statsFromBytes(src, bpr, w, h, fi.kind);
      res.id = id | 0; res.fmt = rec.fmt;
      return JSON.stringify(res);
    } catch (e) { return 'ERR stat ' + id + ': ' + ((e && e.message) || e); }
    finally { try { buf?.unmap(); buf?.destroy(); } catch (_) {} }
  };
  window.__nxTexPng = async (id, mip, opts, layer) => {
    const rec = textures.get(id | 0);
    if (!rec) return { err: 'no texture ' + id };
    if (!ensureTex(rec)) return { err: 'remat texture ' + id };
    rec.lastUse = presentFrame;
    mip = mip | 0;
    layer = layer | 0;
    const fi = texFmtInfo(rec.fmt);
    if (!fi) return { err: 'unsupported format ' + rec.fmt };
    const w = Math.max(1, rec.w >> mip), h = Math.max(1, rec.h >> mip);
    const bpr = Math.ceil(w * fi.bpp / 256) * 256, size = bpr * h;
    let buf = null;
    try {
      await device.queue.onSubmittedWorkDone();
      buf = device.createBuffer({ size, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
      const e = device.createCommandEncoder();
      e.copyTextureToBuffer({ texture: rec.tex, mipLevel: mip, origin: { x: 0, y: 0, z: layer } }, { buffer: buf, bytesPerRow: bpr, rowsPerImage: h }, { width: w, height: h, depthOrArrayLayers: 1 });
      device.queue.submit([e.finish()]);
      await buf.mapAsync(GPUMapMode.READ);
      const src = new Uint8Array(buf.getMappedRange());
      const st = statsFromBytes(src, bpr, w, h, fi.kind);
      const got = bytesToPng(src, bpr, w, h, fi.kind, opts || { autoGain: true });
      return { id: id | 0, fmt: rec.fmt, w, h, stats: st, gain: got.gain, max: got.max, mean: got.mean, url: got.url };
    } catch (e) { return { err: 'png ' + id + ': ' + ((e && e.message) || e) }; }
    finally { try { buf?.unmap(); buf?.destroy(); } catch (_) {} }
  };
  // Convert a mapped texture readback to a small PNG data URL (for debugging intermediate render targets).
  function bytesToPng(src, bpr, w, h, kind, opts) {
    opts = opts || {};
    const step = Math.max(1, Math.ceil(w / (opts.maxW || 480)));
    const dw = Math.max(1, Math.floor(w / step)), dh = Math.max(1, Math.floor(h / step));
    const cv = document.createElement('canvas'); cv.width = dw; cv.height = dh;
    const c2d = cv.getContext('2d'); const img = c2d.createImageData(dw, dh); const id = img.data;
    const dv = new DataView(src.buffer, src.byteOffset, src.byteLength);
    const bpp = kind === '8x4' ? 4 : kind === 'f16x4' ? 8 : kind === 'f16x2' ? 4 : kind === 'f16x1' ? 2 : kind === 'r11' ? 4 : kind === 'f32x4' ? 16 : kind === 'f32x2' ? 8 : kind === 'f32x1' ? 4 : kind === '8x2' ? 2 : 1;
    const read = (x, y, out) => {
      const p = y * bpr + x * bpp;
      if (kind === '8x4') { out[0] = src[p] / 255; out[1] = src[p + 1] / 255; out[2] = src[p + 2] / 255; }
      else if (kind === 'f16x4') { out[0] = __nxHalfToF32(dv.getUint16(p, true)); out[1] = __nxHalfToF32(dv.getUint16(p + 2, true)); out[2] = __nxHalfToF32(dv.getUint16(p + 4, true)); }
      else if (kind === 'f16x2') { out[0] = out[1] = __nxHalfToF32(dv.getUint16(p, true)); out[2] = __nxHalfToF32(dv.getUint16(p + 2, true)); }
      else if (kind === 'f16x1') { out[0] = out[1] = out[2] = __nxHalfToF32(dv.getUint16(p, true)); }
      else if (kind === 'r11') { const v = dv.getUint32(p, true); out[0] = __nxUfloat11(v & 0x7ff); out[1] = __nxUfloat11((v >> 11) & 0x7ff); out[2] = __nxUfloat10((v >> 22) & 0x3ff); }
      else if (kind === 'f32x4') { out[0] = dv.getFloat32(p, true); out[1] = dv.getFloat32(p + 4, true); out[2] = dv.getFloat32(p + 8, true); }
      else if (kind === 'f32x2') { out[0] = out[1] = dv.getFloat32(p, true); out[2] = dv.getFloat32(p + 4, true); }
      else if (kind === 'f32x1') { out[0] = out[1] = out[2] = dv.getFloat32(p, true); }
      else if (kind === '8x2') { out[0] = src[p] / 255; out[1] = src[p + 1] / 255; out[2] = 0; }
      else { out[0] = out[1] = out[2] = src[p] / 255; }
    };
    const v = [0, 0, 0];
    let mx = 1e-9, sum = 0, n = 0;
    for (let y = 0; y < dh; y++) for (let x = 0; x < dw; x++) {
      read(Math.min(w - 1, x * step), Math.min(h - 1, y * step), v);
      for (let k = 0; k < 3; k++) if (Number.isFinite(v[k])) { mx = Math.max(mx, Math.abs(v[k])); sum += Math.abs(v[k]); }
      n++;
    }
    const mean = sum / Math.max(1, n * 3);
    let gain = opts.gain !== undefined ? opts.gain : ((opts.autoGain || opts.signed) && mx > 1.25 ? 1 / mx : 1);
    if (gain === 0) gain = 1;
    const gamma = opts.gamma !== false && !opts.signed;
    for (let y = 0; y < dh; y++) for (let x = 0; x < dw; x++) {
      read(Math.min(w - 1, x * step), Math.min(h - 1, y * step), v);
      const o = (y * dw + x) * 4;
      for (let k = 0; k < 3; k++) {
        let q = opts.signed ? (v[k] * gain * 0.5 + 0.5) : (v[k] * gain);
        if (!Number.isFinite(q)) q = 0;
        q = Math.max(0, Math.min(1, q));
        if (gamma) q = Math.pow(q, 1 / 2.2);
        id[o + k] = Math.round(q * 255);
      }
      id[o + 3] = 255;
    }
    c2d.putImageData(img, 0, 0);
    return { url: cv.toDataURL('image/png'), gain, max: mx, mean };
  }
  // Snapshot textures right after a draw of `sn.pipe` (in-page, mid-frame): results under __nxSnaps.results[tag#occ:tID]
  function queueMidSnap(sn, occ) {
    endPass();
    ensureEnc();
    const items = [];
    for (const tid of sn.tex) {
      const rec = textures.get(tid | 0);
      if (!rec) { snapState.results[sn.tag + '#' + occ + ':t' + tid] = 'ERR no tex'; continue; }
      if (!ensureTex(rec)) { snapState.results[sn.tag + '#' + occ + ':t' + tid] = 'ERR remat'; continue; }
      rec.lastUse = presentFrame;
      const fi = texFmtInfo(rec.fmt);
      if (!fi) { snapState.results[sn.tag + '#' + occ + ':t' + tid] = 'ERR fmt ' + rec.fmt; continue; }
      const bpr = Math.ceil(rec.w * fi.bpp / 256) * 256, size = bpr * rec.h;
      try {
        const buf = device.createBuffer({ size, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
        enc.copyTextureToBuffer({ texture: rec.tex, mipLevel: 0, origin: { x: 0, y: 0, z: 0 } }, { buffer: buf, bytesPerRow: bpr, rowsPerImage: rec.h }, { width: rec.w, height: rec.h, depthOrArrayLayers: 1 });
        items.push({ tid: tid | 0, buf, bpr, w: rec.w, h: rec.h, kind: fi.kind, fmt: rec.fmt });
      } catch (e) { snapState.results[sn.tag + '#' + occ + ':t' + tid] = 'ERR copy ' + e; }
    }
    submitEnc();
    const done = device.queue.onSubmittedWorkDone();
    done.then(async () => {
      for (const it of items) {
        try {
          await it.buf.mapAsync(GPUMapMode.READ);
          const src = new Uint8Array(it.buf.getMappedRange());
          const res = statsFromBytes(src, it.bpr, it.w, it.h, it.kind);
          res.id = it.tid; res.fmt = it.fmt;
          snapState.results[sn.tag + '#' + occ + ':t' + it.tid] = res;
          if (sn.png) {
            const po = typeof sn.png === 'object' ? sn.png : { autoGain: true };
            const byTex = (sn.optsByTex && sn.optsByTex[it.tid]) || {};
            const got = bytesToPng(src, it.bpr, it.w, it.h, it.kind, Object.assign({}, po, byTex));
            snapState.png[sn.tag + '#' + occ + ':t' + it.tid] = { url: got.url, gain: got.gain, max: got.max, mean: got.mean };
          }
        } catch (e) { snapState.results[sn.tag + '#' + occ + ':t' + it.tid] = 'ERR map ' + e; }
        finally { try { it.buf.unmap(); it.buf.destroy(); } catch (_) {} }
      }
    });
  }
  window.__nxTexels = async (id) => {
    const rec = textures.get(id | 0);
    if (!rec) return 'ERR';
    if (!ensureTex(rec)) return 'ERR remat';
    rec.lastUse = presentFrame;
    const fi = texFmtInfo(rec.fmt);
    if (!fi) return 'ERR fmt';
    const w = rec.w, h = rec.h, bpr = Math.ceil(w * fi.bpp / 256) * 256, size = bpr * h;
    let buf = null;
    try {
      await device.queue.onSubmittedWorkDone();
      buf = device.createBuffer({ size, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
      const e = device.createCommandEncoder();
      e.copyTextureToBuffer({ texture: rec.tex, mipLevel: 0, origin: { x: 0, y: 0, z: 0 } }, { buffer: buf, bytesPerRow: bpr, rowsPerImage: h }, { width: w, height: h, depthOrArrayLayers: 1 });
      device.queue.submit([e.finish()]);
      await buf.mapAsync(GPUMapMode.READ);
      const src = new Uint8Array(buf.getMappedRange());
      const dv = new DataView(src.buffer, src.byteOffset, src.byteLength);
      const out = [];
      for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
        const p = y * bpr + x * fi.bpp; let v = [0, 0, 0, 0];
        if (fi.kind === 'f16x1') v = [__nxHalfToF32(dv.getUint16(p, true))];
        else if (fi.kind === 'f16x2') v = [__nxHalfToF32(dv.getUint16(p, true)), __nxHalfToF32(dv.getUint16(p + 2, true))];
        else if (fi.kind === 'f16x4') v = [0, 1, 2, 3].map((k) => __nxHalfToF32(dv.getUint16(p + 2 * k, true)));
        else if (fi.kind === 'r11') { const q = dv.getUint32(p, true); v = [__nxUfloat11(q & 0x7ff), __nxUfloat11((q >> 11) & 0x7ff), __nxUfloat10((q >> 22) & 0x3ff), 1]; }
        else if (fi.kind === 'f32x4') v = [0, 1, 2, 3].map((k) => dv.getFloat32(p + 4 * k, true));
        else if (fi.kind === '8x4') v = [src[p] / 255, src[p + 1] / 255, src[p + 2] / 255, src[p + 3] / 255];
        out.push(v);
      }
      return JSON.stringify(out);
    } catch (e) { return 'ERR ' + e; }
    finally { try { buf?.unmap(); buf?.destroy(); } catch (_) {} }
  };
  window.__nxBufInfo = () => Array.from(gbufs.entries()).map(([k, v]) => ({ k, cap: v.cap, off: v.off || 0, dedicated: !!v.dedicated, lastUse: v.lastUse || 0, age: presentFrame - (v.lastUse || 0) }));
  window.__nxResCount = () => ({ textures: textures.size, views: views.size, bg: bgCache.size, cbg: cbgCache.size, gbufs: gbufs.size, gbufSlabs: gbufSlabs.length,
    pipelines: pipelines.size, pipesLive: Array.from(pipelines.values()).filter(r => r && !r.evicted).length, pipeEvicted: stats.pipeEvicted || 0, pipeRebuilt: stats.pipeRebuilt || 0,
    modules: modules.size, shaderCode: shaderCode.size, mirrors: mirrors.size, storageMirrors: storageMirrors.size,
    depthMirrors: depthMirrors.size, readSnapshots: readSnapshots.size, dummyTargets: dummyTargets.size, taauHist: taauHist.size, fallbackViews: fallbackViews.size, samplers: samplers.size, patchedVs: patchedVsModules.size });
  window.__nxWriteBufU32 = (key, byteOff, arr) => {
    const rec = gbufs.get(key);
    if (!rec) return 'ERR no buf ' + key;
    try {
      device.queue.writeBuffer(rec.buf, (rec.off || 0) + (byteOff | 0), new Uint32Array(arr));
      return 'ok';
    } catch (e) { return 'ERR ' + e; }
  };
  window.__nxDumpBuf = async (key, n) => {
    const rec = gbufs.get(key);
    if (!rec) return 'ERR no buf ' + key;
    n = Math.min(n || 1024, rec.cap);
    let rb = null;
    try {
      await device.queue.onSubmittedWorkDone();
      rb = device.createBuffer({ size: n, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
      const e = device.createCommandEncoder();
      e.copyBufferToBuffer(rec.buf, rec.off || 0, rb, 0, n);
      device.queue.submit([e.finish()]);
      await rb.mapAsync(GPUMapMode.READ);
      const u = new Uint32Array(rb.getMappedRange()).slice(0, Math.min(n >>> 2, 512));
      return JSON.stringify(Array.from(u));
    } catch (e) { return 'ERR ' + e; }
    finally { try { rb?.unmap(); rb?.destroy(); } catch (_) {} }
  };
  window.__nxDumpTex = async (id) => {
    const rec = textures.get(id | 0);
    if (!rec) return 'ERR no texture ' + id;
    if (!ensureTex(rec)) return 'ERR remat texture ' + id;
    rec.lastUse = presentFrame;
    const fmt = rec.fmt, w = rec.w, h = rec.h;
    if (rec.dim === '3d') return 'ERR unsupported dump dim3d ' + fmt;
    let kind = '', bpp = 4;
    if (/^(rgba8|bgra8)/.test(fmt)) { kind = '8x4'; bpp = 4; }
    else if (/^rgba16float/.test(fmt)) { kind = 'f16x4'; bpp = 8; }
    else if (/^rg16float/.test(fmt)) { kind = 'f16x2'; bpp = 4; }
    else if (/^r16float/.test(fmt)) { kind = 'f16x1'; bpp = 2; }
    else if (/^rg11b10ufloat/.test(fmt)) { kind = 'r11'; bpp = 4; }
    else if (/^rgba32float/.test(fmt)) { kind = 'f32x4'; bpp = 16; }
    else if (/^rg32float/.test(fmt)) { kind = 'f32x2'; bpp = 8; }
    else if (/^r32float/.test(fmt)) { kind = 'f32x1'; bpp = 4; }
    else if (/^rg8/.test(fmt)) { kind = '8x2'; bpp = 2; }
    else if (/^r8/.test(fmt)) { kind = '8x1'; bpp = 1; }
    else return 'ERR unsupported dump format ' + fmt;
    const bpr = Math.ceil(w * bpp / 256) * 256, size = bpr * h;
    let buf = null;
    try {
      await device.queue.onSubmittedWorkDone();
      buf = device.createBuffer({ size, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
      const e = device.createCommandEncoder();
      e.copyTextureToBuffer({ texture: rec.tex, mipLevel: 0, origin: { x: 0, y: 0, z: 0 } },
        { buffer: buf, bytesPerRow: bpr, rowsPerImage: h }, { width: w, height: h, depthOrArrayLayers: 1 });
      device.queue.submit([e.finish()]);
      await buf.mapAsync(GPUMapMode.READ);
      const src = new Uint8Array(buf.getMappedRange());
      const dv = new DataView(src.buffer, src.byteOffset, src.byteLength);
      const c = document.createElement('canvas'); c.width = w; c.height = h;
      const ctx2 = c.getContext('2d');
      const img = ctx2.createImageData(w, h);
      const dst = img.data, bgra = fmt.startsWith('bgra8');
      const cl = (v) => { v = v || 0; return Math.max(0, Math.min(255, Math.round(v * 255))); };
      for (let y = 0; y < h; y++) {
        let si = y * bpr, di = y * w * 4;
        for (let x = 0; x < w; x++, di += 4) {
          if (kind === '8x4') {
            dst[di] = src[si + (bgra ? 2 : 0)]; dst[di + 1] = src[si + 1]; dst[di + 2] = src[si + (bgra ? 0 : 2)]; dst[di + 3] = src[si + 3]; si += 4;
          } else if (kind === 'f16x4') {
            dst[di] = cl(__nxHalfToF32(dv.getUint16(si, true))); dst[di + 1] = cl(__nxHalfToF32(dv.getUint16(si + 2, true)));
            dst[di + 2] = cl(__nxHalfToF32(dv.getUint16(si + 4, true))); dst[di + 3] = 255; si += 8;
          } else if (kind === 'f16x2') {
            const r = __nxHalfToF32(dv.getUint16(si, true)), g = __nxHalfToF32(dv.getUint16(si + 2, true));
            dst[di] = cl(r); dst[di + 1] = cl(g); dst[di + 2] = 0; dst[di + 3] = 255; si += 4;
          } else if (kind === 'f16x1') {
            const v = cl(__nxHalfToF32(dv.getUint16(si, true))); dst[di] = v; dst[di + 1] = v; dst[di + 2] = v; dst[di + 3] = 255; si += 2;
          } else if (kind === 'r11') {
            const v = dv.getUint32(si, true); dst[di] = cl(__nxUfloat11(v & 0x7ff)); dst[di + 1] = cl(__nxUfloat11((v >> 11) & 0x7ff));
            dst[di + 2] = cl(__nxUfloat10((v >> 22) & 0x3ff)); dst[di + 3] = 255; si += 4;
          } else if (kind === 'f32x4') {
            dst[di] = cl(dv.getFloat32(si, true)); dst[di + 1] = cl(dv.getFloat32(si + 4, true));
            dst[di + 2] = cl(dv.getFloat32(si + 8, true)); dst[di + 3] = 255; si += 16;
          } else if (kind === 'f32x2') {
            dst[di] = cl(dv.getFloat32(si, true)); dst[di + 1] = cl(dv.getFloat32(si + 4, true)); dst[di + 2] = 0; dst[di + 3] = 255; si += 8;
          } else if (kind === 'f32x1') {
            const v = cl(dv.getFloat32(si, true)); dst[di] = v; dst[di + 1] = v; dst[di + 2] = v; dst[di + 3] = 255; si += 4;
          } else if (kind === '8x2') {
            dst[di] = src[si]; dst[di + 1] = src[si + 1]; dst[di + 2] = 0; dst[di + 3] = 255; si += 2;
          } else {
            dst[di] = dst[di + 1] = dst[di + 2] = src[si]; dst[di + 3] = 255; si += 1;
          }
        }
      }
      ctx2.putImageData(img, 0, 0);
      return c.toDataURL('image/png');
    } catch (e) {
      return 'ERR dump ' + id + ': ' + ((e && e.message) || e);
    } finally {
      try { buf?.unmap(); buf?.destroy(); } catch (_) {}
    }
  };

  init().then(() => {
    try {
      const bc = new BroadcastChannel(CHANNEL);
      bc.onmessage = (ev) => {
        const d = ev.data;
        if (!d) return;
        if (d.inputAddr) attachInputSab(d.inputAddr);
        if (d.movieCtrl) attachMovieBridge(d.movieCtrl, d.movieCfg, d.moviePkt, d.movieSlots);
        if (d.type === 'batch') enqueue('batch', async () => {
          const slot = arenaSlotIdx;
          arenaSlotIdx = (arenaSlotIdx + 1) & 3;
          curArenaSlot = slot;
          let scheduled = false;
          try {
            // Four-buffered arenas: wait for the batch that previously used this slot to finish on the GPU, then encode
            // this batch while earlier slots' batches are still executing.
            const tw0 = performance.now();
            await arenaDone[slot];
            const tw1 = performance.now();
            stats.arenaWaitMs += tw1 - tw0;
            arenaCur = arenaSlots[slot];
            const tb0 = performance.now();
            await processBatch(d);
            const tb1 = performance.now();
            const syncList = curBatchGbufSync.size ? Array.from(curBatchGbufSync.entries()) : null;
            curBatchGbufSync.clear();
            submitEnc();
            const tb2 = performance.now();
            const done = (device && device.queue && device.queue.onSubmittedWorkDone)
              ? device.queue.onSubmittedWorkDone().catch((e) => { reportError('gpu wait: ' + e); })
              : Promise.resolve();
            arenaDone[slot] = done;
            scheduled = true;
            // The batch's JSON text and ring blob are fully consumed once its GPU commands are submitted (queue.writeBuffer and
            // texture uploads capture their source bytes synchronously), so release the worker's batch ring slot right away
            // instead of waiting for GPU completion. The arena buffers themselves remain guarded by arenaDone (GPU completion).
            ackBatch(d.seq, d.ackAddr);
            done.then(() => { stats.gpuActMs += performance.now() - tb2; stats.gpuActN++; if (syncList) publishGpuSync(syncList); });
            const gw = tw1 - tw0;
            const pb = tb1 - tb0, sb = tb2 - tb1;
            stats.pbMs += pb; stats.subMs += sb; stats.gpuMs += gw; stats.batchMs += pb + sb + gw;
            if (pb > stats.maxPbMs) stats.maxPbMs = pb;
            if (gw > stats.maxGpuMs) stats.maxGpuMs = gw;
          } catch (e) {
            stats.batchErr = (stats.batchErr || 0) + 1;
            reportError('batch task: ' + ((e && e.stack) || e));
          } finally {
            if (!scheduled) ackBatch(d.seq, d.ackAddr);
          }
        }, performance.now());
        else if (d.type === 'present') enqueue('present', () => present(d), performance.now());
        else if (d.type === 'movie') {
          if (movieWorker) { try { movieWorker.postMessage({ type: 'poke' }); } catch (_) {} }
          else moviePoll();
        }
      };
      window.__nxPresenter.channel = bc;
    } catch (e) { log('C2 PRESENTER: BroadcastChannel unavailable: ' + e); }
  }).catch((e) => log('C2 PRESENTER: init failed: ' + ((e && e.stack) || e)));
})();
