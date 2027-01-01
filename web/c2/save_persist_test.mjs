// Unit test for web/c2/save_persist.js with a minimal in-memory Emscripten-FS + IndexedDB mock.
// Run: node web/c2/save_persist_test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import vm from 'node:vm';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = readFileSync(path.join(here, 'save_persist.js'), 'utf8');
const SAVE_DIR = '.\\FortunesWeaveRecompPC\\save';
const ACCT = '/.' + '\\FortunesWeaveRecompPC\\save/account/0100000000000000706d635257464546';

// ---- minimal Emscripten FS (POSIX: only '/' separates path segments, backslashes are ordinary chars) ----
const S_IFDIR = 0o040000, S_IFREG = 0o100000;
function makeFS() {
  const root = { name: '', parent: null, mode: S_IFDIR, children: new Map(), contents: new Uint8Array(0) };
  let nextFd = 10;
  const streams = new Map();
  const nodeFor = (p) => {
    const segs = String(p).split('/').filter(Boolean);
    let cur = root;
    for (const seg of segs) {
      if (seg === '.') continue;
      if (seg === '..') { cur = cur.parent || root; continue; }
      if (!cur.children || !cur.children.has(seg)) return null;
      cur = cur.children.get(seg);
    }
    return cur;
  };
  const parentAndName = (p) => {
    const segs = String(p).split('/').filter(Boolean);
    const name = segs.pop();
    let cur = root;
    for (const seg of segs) {
      if (seg === '.') continue;
      if (seg === '..') { cur = cur.parent || root; continue; }
      if (!cur.children.has(seg)) throw new Error('ENOENT ' + p);
      cur = cur.children.get(seg);
    }
    return { parent: cur, name };
  };
  const mkNode = (parent, name, mode) => ({ name, parent, mode, children: mode === S_IFDIR ? new Map() : null, contents: mode === S_IFDIR ? null : new Uint8Array(0) });
  const ret = {
    cwd: () => '/',
    isDir: (m) => (m & 0o170000) === S_IFDIR,
    isFile: (m) => (m & 0o170000) === S_IFREG,
    getPath(node) {
      const parts = [];
      for (let n = node; n && n.parent; n = n.parent) parts.unshift(n.name);
      return '/' + parts.join('/');
    },
    stat(p) { const n = nodeFor(p); if (!n) throw new Error('ENOENT ' + p); return { mode: n.mode, size: n.contents ? n.contents.length : 0 }; },
    readdir(p) {
      const n = nodeFor(p); if (!n || !n.children) throw new Error('ENOTDIR ' + p);
      return ['.', '..', ...n.children.keys()];
    },
    mkdir(p) {
      const { parent, name } = parentAndName(p);
      if (parent.children.has(name)) throw new Error('EEXIST ' + p);
      parent.children.set(name, mkNode(parent, name, S_IFDIR));
    },
    mkdirTree(p) {
      let cur = root;
      for (const seg of String(p).split('/').filter(Boolean)) {
        if (seg === '.') continue;
        if (!cur.children.has(seg)) cur.children.set(seg, mkNode(cur, seg, S_IFDIR));
        cur = cur.children.get(seg);
      }
    },
    rmdir(p) {
      const { parent, name } = parentAndName(p);
      const n = parent.children.get(name);
      if (!n || !n.children) throw new Error('ENOENT ' + p);
      if (n.children.size) throw new Error('ENOTEMPTY ' + p);
      parent.children.delete(name);
    },
    unlink(p) {
      const { parent, name } = parentAndName(p);
      const n = parent.children.get(name);
      if (!n || n.children) throw new Error('ENOENT ' + p);
      parent.children.delete(name);
    },
    rename(oldP, newP) {
      const a = parentAndName(oldP), b = parentAndName(newP);
      const n = a.parent.children.get(a.name);
      if (!n) throw new Error('ENOENT ' + oldP);
      a.parent.children.delete(a.name);
      n.name = b.name; n.parent = b.parent;
      b.parent.children.set(b.name, n);
    },
    open(p, flags) {
      let n = nodeFor(p);
      if (!n) {
        if (!(flags & 64)) throw new Error('ENOENT ' + p);
        const { parent, name } = parentAndName(p);
        n = mkNode(parent, name, S_IFREG);
        parent.children.set(name, n);
      }
      if (flags & 512) n.contents = new Uint8Array(0);
      const stream = { fd: nextFd++, path: ret.getPath(n), node: n, position: 0, flags, closed: false };
      streams.set(stream.fd, stream);
      return stream;
    },
    write(stream, buffer, offset, length, position) {
      if (stream.closed) throw new Error('EBADF');
      const at = typeof position === 'number' ? position : stream.position;
      const end = at + length;
      if (end > stream.node.contents.length) {
        const next = new Uint8Array(end);
        next.set(stream.node.contents);
        stream.node.contents = next;
      }
      stream.node.contents.set(buffer.subarray(offset, offset + length), at);
      if (typeof position !== 'number') stream.position = end;
      return length;
    },
    writev(stream, iov, iovcnt, position) {
      let total = 0;
      for (const chunk of iov) total += ret.write(stream, chunk, 0, chunk.length, typeof position === 'number' ? position + total : undefined);
      return total;
    },
    close(stream) { if (!stream.closed) { stream.closed = true; streams.delete(stream.fd); } },
    getStreamChecked(fd) { const s = streams.get(fd); if (!s) throw new Error('EBADF'); return s; },
    doTruncate(stream, node, len) {
      const next = new Uint8Array(len);
      next.set(node.contents.subarray(0, Math.min(len, node.contents.length)));
      node.contents = next;
    },
    ftruncate(fd, len) { const s = ret.getStreamChecked(fd); ret.doTruncate(s, s.node, len); },
    truncate(p, len) { const n = nodeFor(p); if (!n) throw new Error('ENOENT'); ret.doTruncate(null, n, len); },
    readFile(p) {
      const n = nodeFor(p); if (!n || n.children) throw new Error('ENOENT ' + p);
      return new Uint8Array(n.contents);
    },
    writeFile(p, data, opts = {}) {
      const s = ret.open(p, opts.flags ?? (512 | 64 | 1));
      ret.write(s, data, 0, data.byteLength);
      ret.close(s);
    },
    createDataFile(parent, name, data) { ret.writeFile(String(parent) + '/' + name, data); },
  };
  return ret;
}

// ---- minimal IndexedDB mock (persistent across simulated reloads) ----
const databases = new Map();
function makeIndexedDB() {
  return {
    open(name, version) {
      const req = {};
      setTimeout(() => {
        let stores = databases.get(name);
        const fresh = !stores;
        if (fresh) { stores = new Map(); databases.set(name, stores); }
        const db = {
          objectStoreNames: { contains: (n) => stores.has(n) },
          createObjectStore(n) { stores.set(n, new Map()); },
          close() {},
          transaction(storeName) {
            const data = stores.get(storeName);
            const tx = {};
            tx.objectStore = () => ({
              get(key) { const r = {}; setTimeout(() => { r.result = data.get(key); r.onsuccess?.(); }, 0); return r; },
              put(value, key) { data.set(key, value); setTimeout(() => { tx.oncomplete?.(); }, 0); },
            });
            return tx;
          },
        };
        req.result = db;
        if (fresh && req.onupgradeneeded) req.onupgradeneeded();
        req.onsuccess?.();
      }, 0);
      return req;
    },
  };
}

function loadRuntime() {
  const logs = [];
  const deps = new Set();
  let idle = [];
  const FS = makeFS();
  const Module = {
    print: (s) => logs.push(s),
    preRun: [],
    addRunDependency: (k) => deps.add(k),
    removeRunDependency: (k) => { deps.delete(k); if (!deps.size) { const w = idle; idle = []; w.forEach((r) => r()); } },
  };
  Object.assign(globalThis, {
    FS, Module, indexedDB: makeIndexedDB(), ENVIRONMENT_IS_PTHREAD: false,
    O_WRONLY: 1, O_RDWR: 2, O_CREAT: 64, O_TRUNC: 512, O_APPEND: 1024,
    window: globalThis, document: { addEventListener() {}, visibilityState: 'visible' },
  });
  delete globalThis.WorkerGlobalScope;
  vm.runInThisContext(source, { filename: 'save_persist.js' });
  return {
    FS, Module, logs, save: globalThis.__nxSave,
    async boot() {
      for (const fn of Module.preRun) fn();
      if (deps.size) await new Promise((resolve) => idle.push(resolve));
    },
  };
}

const pattern = (n, seed) => { const b = new Uint8Array(n); for (let i = 0; i < n; i++) b[i] = (i * 31 + seed) & 255; return b; };
const record = () => databases.get('emblemweave-saves').get('snapshots').get('current');

// ---- 1. first boot: no saved data, game writes .meta (real runtime write path: tmp + rename) ----
let rt = loadRuntime();
await rt.boot();
assert.ok(rt.logs.some((l) => /C2 SAVE: no saved data/.test(l)), 'first boot reports empty IndexedDB');
const metaBytes = new TextEncoder().encode('size=67108864\njournal=67108864\n');
rt.FS.mkdirTree('/.' + '\\FortunesWeaveRecompPC\\save/account/0100000000000000706d635257464546');
rt.FS.writeFile(ACCT + '.meta.tmp', metaBytes);
rt.FS.rename(ACCT + '.meta.tmp', ACCT + '.meta');
await rt.save.flush();
let rec = record();
assert.deepEqual(rec.files.map((f) => f.path), [SAVE_DIR + '/account/0100000000000000706d635257464546.meta']);
assert.equal(rec.files[0].data.byteLength, metaBytes.byteLength);

// ---- 2. game writes save slots (Auto via write/close, Global via tmp+rename), then deletes Global ----
const autoBytes = pattern(131072, 7);
const globalBytes = pattern(4096, 99);
rt.FS.mkdirTree(ACCT + '/000');
rt.FS.writeFile(ACCT + '/000/Auto', autoBytes);
rt.FS.writeFile(ACCT + '/Global.tmp', globalBytes);
rt.FS.rename(ACCT + '/Global.tmp', ACCT + '/Global');
await rt.save.flush();
rec = record();
assert.deepEqual(rec.files.map((f) => f.path.split('/').slice(-1)[0]).sort(), ['0100000000000000706d635257464546.meta', 'Auto', 'Global']);
assert.deepEqual(rec.files.find((f) => f.path.endsWith('/Auto')).data, autoBytes);

rt.FS.unlink(ACCT + '/Global');
await rt.save.flush();
rec = record();
assert.equal(rec.files.some((f) => f.path.endsWith('/Global')), false, 'unlink mirrored to IndexedDB');
assert.equal(rec.files.length, 2);
assert.deepEqual(rec.files.find((f) => f.path.endsWith('/Auto')).data, autoBytes);
const savedLogs = rt.logs.slice();

// ---- 3. simulated reload: new FS + runtime restores before main (run dependency resolves) ----
rt = loadRuntime();
await rt.boot();
assert.ok(rt.logs.some((l) => /C2 SAVE: restored 2 file\(s\), 131103 byte\(s\)/.test(l)), 'restore log: ' + rt.logs.join(' | '));
assert.deepEqual(rt.FS.readFile(ACCT + '/000/Auto'), autoBytes, 'Auto bytes restored exactly');
assert.throws(() => rt.FS.stat(ACCT + '/Global'), 'deleted Global is not restored');
assert.equal(rt.FS.stat(ACCT + '.meta').size, metaBytes.byteLength);

// ---- 4. a stored path outside the save tree is rejected on restore ----
const raw = record();
raw.files.push({ path: 'tmp/evil.bin', size: 4, data: new Uint8Array([1, 2, 3, 4]) });
rt = loadRuntime();
await rt.boot();
assert.throws(() => rt.FS.stat('/tmp/evil.bin'), 'restore never writes outside the save tree');

console.log('SAVE PERSIST TEST PASS');
console.log('  saved logs:', savedLogs.join(' | '));
console.log('  restored:', rt.logs.filter((l) => /C2 SAVE/.test(l)).join(' | '));
