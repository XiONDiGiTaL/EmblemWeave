// C2 save persistence: keeps the game's save tree across reloads.
//
// The web runtime's filesystem is Emscripten MEMFS, so the nn::fs save data under
// ".\FortunesWeaveRecompPC\save" disappears when the page is closed. The game threads run in
// pthread workers, but every filesystem syscall is proxied to the page main thread (the FS
// below lives there), so this post-js wraps the main-thread FS operations that touch the save
// tree, snapshots the tree into IndexedDB after saves settle, and restores it before wasm
// main() starts (through a Module run dependency).
//
// Stored shape (one IndexedDB record, replaced atomically per flush):
//   { v: 1, savedAt, dirs: [raw FS path relative to '/'], files: [{ path, size, data: Uint8Array }], bytes }
// Paths keep the raw directory component (".\FortunesWeaveRecompPC\save") because backslashes
// are ordinary characters in Emscripten's POSIX paths; restore recreates the exact same tree.
(function () {
  'use strict';
  if (typeof window === 'undefined' || typeof document === 'undefined') return;
  if (typeof WorkerGlobalScope !== 'undefined' && self instanceof WorkerGlobalScope) return;
  if (typeof ENVIRONMENT_IS_PTHREAD !== 'undefined' && ENVIRONMENT_IS_PTHREAD) return;
  if (typeof FS === 'undefined' || typeof Module === 'undefined') return;
  if (!Module.addRunDependency || !Module.removeRunDependency) return;

  const DB_NAME = 'emblemweave-saves';
  const STORE = 'snapshots';
  const RECORD_KEY = 'current';
  const SNAPSHOT_VERSION = 1;
  const SAVE_ROOT = '/FortunesWeaveRecompPC/save';
  const FALLBACK_ROOT = '/save';
  const LOG_PREFIX = 'C2 SAVE: ';

  function log(message) {
    try {
      const text = LOG_PREFIX + message;
      if (typeof Module.print === 'function') Module.print(text);
      else console.log(text);
    } catch (_) { /* logging must never break the game */ }
  }

  const state = {
    ready: false,          // restore finished (or failed) and the hooks are live
    available: true,       // IndexedDB could be opened
    restoring: false,
    files: 0,
    bytes: 0,
    flushes: 0,
    lastSavedAt: 0,
    lastReason: '',
    lastError: '',
  };
  let internal = false;    // true while this module itself reads/writes FS
  let dirty = false;
  let timer = 0;
  let timerDue = 0;
  let flushing = false;
  let flushAgain = false;
  let lastLogged = '';
  let restoreStarted = false;
  let restoreTimedOut = false;
  let dbPromise = null;

  // ---------------------------------------------------------------------------------------
  // Path matching
  // ---------------------------------------------------------------------------------------
  function normPath(path) {
    if (typeof path !== 'string' || !path) return '';
    let s = path.replace(/\\/g, '/');
    if (s[0] !== '/') {
      let cwd = '/';
      try { cwd = FS.cwd(); } catch (_) {}
      s = cwd + '/' + s;
    }
    const parts = [];
    for (const seg of s.split('/')) {
      if (!seg || seg === '.') continue;
      if (seg === '..') { parts.pop(); continue; }
      parts.push(seg);
    }
    return '/' + parts.join('/');
  }

  function isSavePath(path) {
    const n = normPath(path);
    if (!n) return false;
    return n === SAVE_ROOT || n.startsWith(SAVE_ROOT + '/') ||
           n === FALLBACK_ROOT || n.startsWith(FALLBACK_ROOT + '/');
  }

  function isSaveRootName(name) {
    const n = normPath('/' + name);
    return n === SAVE_ROOT || n === FALLBACK_ROOT;
  }

  function pathOf(pathOrNode) {
    if (typeof pathOrNode === 'string') return pathOrNode;
    if (pathOrNode && typeof FS.getPath === 'function') {
      try { return FS.getPath(pathOrNode); } catch (_) {}
    }
    return '';
  }

  // ---------------------------------------------------------------------------------------
  // Snapshot (MEMFS -> plain JS objects)
  // ---------------------------------------------------------------------------------------
  function collectSnapshot() {
    const dirs = [];
    const files = [];
    let bytes = 0;
    let rootNames;
    try { rootNames = FS.readdir('/'); } catch (_) { rootNames = []; }
    for (const name of rootNames) {
      if (name === '.' || name === '..' || !isSaveRootName(name)) continue;
      const walk = (abs, rel, depth) => {
        if (depth > 32) return;
        let st;
        try { st = FS.stat(abs); } catch (_) { return; }
        if (FS.isDir(st.mode)) {
          dirs.push(rel);
          let entries;
          try { entries = FS.readdir(abs); } catch (_) { return; }
          for (const entry of entries) {
            if (entry === '.' || entry === '..') continue;
            walk(abs + '/' + entry, rel + '/' + entry, depth + 1);
          }
        } else if (FS.isFile(st.mode)) {
          let data;
          try { data = FS.readFile(abs, { encoding: 'binary' }); } catch (_) { return; }
          const copy = new Uint8Array(data);   // detach from MEMFS storage
          files.push({ path: rel, size: copy.byteLength, data: copy });
          bytes += copy.byteLength;
        }
      };
      walk('/' + name, name, 0);
    }
    return { v: SNAPSHOT_VERSION, savedAt: Date.now(), dirs, files, bytes };
  }

  // ---------------------------------------------------------------------------------------
  // Restore (IndexedDB -> MEMFS), before main()
  // ---------------------------------------------------------------------------------------
  function applySnapshot(snap) {
    if (!snap || snap.v !== SNAPSHOT_VERSION || !Array.isArray(snap.files)) {
      return { files: 0, bytes: 0 };
    }
    const dirs = Array.isArray(snap.dirs) ? snap.dirs : [];
    for (const d of dirs) {
      if (typeof d !== 'string' || !d || d.includes('\0')) continue;
      try { FS.mkdirTree('/' + d); } catch (_) { /* already there */ }
    }
    let count = 0;
    let bytes = 0;
    for (const f of snap.files) {
      if (!f || typeof f.path !== 'string' || !f.path || f.path.includes('\0')) continue;
      let data = f.data;
      if (data instanceof ArrayBuffer) data = new Uint8Array(data);
      else if (ArrayBuffer.isView(data) && !(data instanceof Uint8Array)) {
        data = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
      }
      if (!(data instanceof Uint8Array)) continue;
      const abs = '/' + f.path;
      if (!isSavePath(abs)) continue;   // never write outside the save tree
      const slash = abs.lastIndexOf('/');
      if (slash > 0) {
        try { FS.mkdirTree(abs.slice(0, slash)); } catch (_) { /* already there */ }
      }
      FS.writeFile(abs, data);
      count++;
      bytes += data.byteLength;
    }
    return { files: count, bytes };
  }

  // ---------------------------------------------------------------------------------------
  // IndexedDB
  // ---------------------------------------------------------------------------------------
  function openDb() {
    if (dbPromise) return dbPromise;
    dbPromise = new Promise((resolve, reject) => {
      let request;
      try {
        request = indexedDB.open(DB_NAME, 1);
      } catch (error) {
        reject(error);
        return;
      }
      request.onupgradeneeded = () => {
        try {
          const db = request.result;
          if (!db.objectStoreNames.contains(STORE)) db.createObjectStore(STORE);
        } catch (_) {}
      };
      request.onsuccess = () => {
        const db = request.result;
        try {
          db.onversionchange = () => { try { db.close(); } catch (_) {} dbPromise = null; };
          db.onclose = () => { dbPromise = null; };
        } catch (_) {}
        resolve(db);
      };
      request.onerror = () => reject(request.error || new Error('indexedDB open failed'));
      request.onblocked = () => reject(new Error('indexedDB open blocked'));
    });
    return dbPromise;
  }

  function idbGet(db, key) {
    return new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, 'readonly');
      const request = tx.objectStore(STORE).get(key);
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error || new Error('indexedDB get failed'));
    });
  }

  function idbPut(db, key, value) {
    return new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, 'readwrite');
      tx.objectStore(STORE).put(value, key);
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error || new Error('indexedDB write failed'));
      tx.onabort = () => reject(tx.error || new Error('indexedDB write aborted'));
    });
  }

  async function restoreSaves() {
    state.restoring = true;
    let db;
    try {
      db = await openDb();
    } catch (error) {
      state.available = false;
      state.lastError = String((error && error.message) || error);
      log('persistence unavailable (' + state.lastError + '); saves stay in memory for this session');
      state.restoring = false;
      return;
    }
    let snap = null;
    try {
      snap = await idbGet(db, RECORD_KEY);
    } catch (error) {
      state.lastError = String((error && error.message) || error);
      log('restore read failed: ' + state.lastError);
    }
    if (restoreTimedOut) {
      state.restoring = false;
      state.ready = true;
      log('restore finished after startup timeout; skipped applying saved files');
      return;
    }
    if (snap) {
      internal = true;
      try {
        const restored = applySnapshot(snap);
        state.files = restored.files;
        state.bytes = restored.bytes;
        log('restored ' + restored.files + ' file(s), ' + restored.bytes + ' byte(s) from IndexedDB');
      } catch (error) {
        state.lastError = String((error && error.message) || error);
        log('restore failed: ' + state.lastError);
      } finally {
        internal = false;
      }
    } else {
      log('no saved data in IndexedDB yet');
    }
    state.restoring = false;
    state.ready = true;
  }

  // ---------------------------------------------------------------------------------------
  // Flush (MEMFS snapshot -> IndexedDB)
  // ---------------------------------------------------------------------------------------
  function scheduleFlush(delayMs, reset) {
    if (!state.available || internal) return;
    dirty = true;
    const now = (typeof performance !== 'undefined' ? performance.now() : Date.now());
    const due = now + delayMs;
    if (timer && !reset && timerDue <= due) return;
    if (timer) clearTimeout(timer);
    timerDue = due;
    timer = setTimeout(() => {
      timer = 0;
      timerDue = 0;
      void flushNow('settled');
    }, delayMs);
  }

  function shortenFlush(delayMs) {
    scheduleFlush(delayMs, false);
  }

  async function flushNow(reason) {
    if (!state.available) return;
    if (flushing) { flushAgain = true; return; }
    if (!dirty) return;
    flushing = true;
    flushAgain = false;
    let snap;
    try {
      internal = true;
      snap = collectSnapshot();
    } catch (error) {
      internal = false;
      flushing = false;
      state.lastError = String((error && error.message) || error);
      log('snapshot failed: ' + state.lastError);
      return;
    }
    internal = false;
    dirty = false;
    try {
      const db = await openDb();
      await idbPut(db, RECORD_KEY, snap);
      state.files = snap.files.length;
      state.bytes = snap.bytes;
      state.flushes++;
      state.lastSavedAt = snap.savedAt;
      state.lastReason = reason || '';
      const signature = snap.files.length + ' file(s), ' + snap.bytes + ' byte(s)';
      if (signature !== lastLogged) {
        lastLogged = signature;
        log('saved ' + signature + ' to IndexedDB');
      }
    } catch (error) {
      dirty = true;
      state.lastError = String((error && error.message) || error);
      log('flush failed: ' + state.lastError);
    } finally {
      flushing = false;
      if (flushAgain || dirty) {
        flushAgain = false;
        scheduleFlush(40, false);
      }
    }
  }

  // ---------------------------------------------------------------------------------------
  // FS hooks: mark the save tree dirty after any operation that changes it
  // ---------------------------------------------------------------------------------------
  function markWrite() { scheduleFlush(300, true); }
  function markCommit() { scheduleFlush(25, false); }

  function wrap(name, after) {
    const original = FS[name];
    if (typeof original !== 'function') return;
    FS[name] = function () {
      const result = original.apply(this, arguments);
      if (!internal) {
        try { after(arguments, result); } catch (_) { /* hooks must never break the FS */ }
      }
      return result;
    };
  }

  function writeFlags(flags) {
    if (typeof flags === 'string') {
      return /[wa+]/.test(flags);
    }
    return (flags & (O_WRONLY | O_RDWR | O_CREAT | O_TRUNC | O_APPEND)) !== 0;
  }

  wrap('open', (args) => {
    const path = pathOf(args[0]);
    if (path && isSavePath(path) && writeFlags(args[1])) markCommit();
  });
  wrap('write', (args) => {
    const stream = args[0];
    const length = Number(args[3]);
    if (stream && length > 0 && isSavePath(stream.path)) markWrite();
  });
  wrap('writev', (args, written) => {
    const stream = args[0];
    if (stream && written > 0 && isSavePath(stream.path)) markWrite();
  });
  wrap('close', (args) => {
    const stream = args[0];
    if (stream && isSavePath(stream.path)) shortenFlush(25);
  });
  wrap('mkdir', (args) => { if (isSavePath(pathOf(args[0]))) markCommit(); });
  wrap('mkdirTree', (args) => { if (isSavePath(pathOf(args[0]))) markCommit(); });
  wrap('rmdir', (args) => { if (isSavePath(pathOf(args[0]))) markCommit(); });
  wrap('unlink', (args) => { if (isSavePath(pathOf(args[0]))) markCommit(); });
  wrap('rename', (args) => {
    if (isSavePath(pathOf(args[0])) || isSavePath(pathOf(args[1]))) markCommit();
  });
  wrap('doTruncate', (args) => {
    const stream = args[0], node = args[1];
    const path = (stream && stream.path) || pathOf(node);
    if (isSavePath(path)) markCommit();
  });
  wrap('truncate', (args) => { if (isSavePath(pathOf(args[0]))) markCommit(); });
  wrap('ftruncate', (args) => {
    try {
      const stream = FS.getStreamChecked(args[0]);
      if (stream && isSavePath(stream.path)) markCommit();
    } catch (_) {}
  });
  wrap('writeFile', (args) => { if (isSavePath(pathOf(args[0]))) markCommit(); });
  wrap('createDataFile', (args) => {
    const path = (args[0] ? String(args[0]) : '') + '/' + (args[1] ? String(args[1]) : '');
    if (isSavePath(path)) markCommit();
  });

  // ---------------------------------------------------------------------------------------
  // Boot gating: restore before wasm main() runs
  // ---------------------------------------------------------------------------------------
  function startRestore() {
    if (restoreStarted) return;
    restoreStarted = true;
    Module.addRunDependency('emblem-save-restore');
    let finished = false;
    let timer = 0;
    const finish = () => {
      if (finished) return;
      finished = true;
      if (timer) clearTimeout(timer);
      try { Module.removeRunDependency('emblem-save-restore'); } catch (_) {}
    };
    // Storage must never be able to hang the game: if IndexedDB does not answer shortly, start with the
    // in-memory filesystem and let restore finish (or skip applying) in the background.
    timer = setTimeout(() => {
      if (finished) return;
      restoreTimedOut = true;
      state.lastError = 'restore timeout';
      log('restore timed out; starting without waiting for IndexedDB');
      finish();
    }, 4000);
    restoreSaves().then(finish, (error) => {
      state.lastError = String((error && error.message) || error);
      log('restore aborted: ' + state.lastError);
      finish();
    });
  }

  const previousPreRun = Module.preRun;
  const preRuns = previousPreRun ? (typeof previousPreRun === 'function' ? [previousPreRun] : Array.from(previousPreRun)) : [];
  preRuns.unshift(startRestore);
  Module.preRun = preRuns;

  // Best-effort flush when the tab is hidden or unloaded.
  try {
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'hidden') void flushNow('hidden');
    });
    window.addEventListener('pagehide', () => { void flushNow('pagehide'); });
    window.addEventListener('beforeunload', () => { void flushNow('beforeunload'); });
  } catch (_) {}

  window.__nxSave = {
    state,
    dbName: DB_NAME,
    store: STORE,
    recordKey: RECORD_KEY,
    isSavePath,
    snapshot: () => { internal = true; try { return collectSnapshot(); } finally { internal = false; } },
    flush: () => flushNow('manual'),
    debug: { normPath, applySnapshot },
  };
})();
