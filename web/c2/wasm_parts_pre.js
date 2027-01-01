// C2 wasm loader (pre-js): online mode loads the engine wasm as staged Worker asset chunks and assembles it client-side.
//
// A single 234 MB Worker-streamed response was truncated mid-body by Cloudflare's edge (with and without compression),
// while each <=20 MB static chunk under /runtime/ is served reliably by the CDN.  The offline/local path is unchanged:
// when a complete local ZIP exists in OPFS (and ?stream=1 is not set) the page fetches /nxrt_lifted_boot.wasm through
// the service worker.  A ZIP-only install that has not yet downloaded the runtime overlay tries the staged parts first
// (so online players always get the rebuilt engine) and falls back to the archive's wasm entry if the network is down.
(function () {
  'use strict';
  var isWorker = typeof self !== 'undefined' && typeof WorkerGlobalScope !== 'undefined' && self instanceof WorkerGlobalScope;
  if (isWorker || typeof window === 'undefined') return;
  if (typeof Module === 'undefined') { window.Module = {}; }

  function isStreamQuery() {
    try { return new URLSearchParams(location.search).get('stream') === '1'; } catch (_) { return false; }
  }

  async function localArchiveState(pack) {
    // 'full' = local ZIP + current runtime overlay (or pack needs no overlay), 'zip' = local ZIP only, 'none' = no local ZIP.
    try {
      if (!pack || !pack.version || !pack.bytes) return 'none';
      if (!navigator.storage || !navigator.storage.getDirectory) return 'none';
      var root = await navigator.storage.getDirectory();
      var dir = await root.getDirectoryHandle('emblemweave-local', { create: false });
      var safe = String(pack.version).slice(0, 16);
      var marker = JSON.parse(await (await (await dir.getFileHandle(safe + '.ready')).getFile()).text());
      if (!marker || marker.version !== pack.version || marker.bytes !== pack.bytes) return 'none';
      var file = await (await dir.getFileHandle(safe + '.zip')).getFile();
      if (file.size !== pack.bytes) return 'none';
      var rt = pack.runtime;
      if (!rt || !(rt.bytes > 0) || !rt.sha256) return 'full';
      try {
        var rm = JSON.parse(await (await (await dir.getFileHandle(safe + '.runtime.ready')).getFile()).text());
        var rf = await (await dir.getFileHandle(safe + '.runtime.wasm')).getFile();
        if (rm && rm.sha256 === rt.sha256 && rm.bytes === rt.bytes && rf.size === rt.bytes) return 'full';
      } catch (_) { /* overlay not downloaded yet */ }
      return 'zip';
    } catch (_) { return 'none'; }
  }

  function waitForController(timeoutMs) {
    return new Promise(function (resolve) {
      if (!('serviceWorker' in navigator)) return resolve(false);
      if (navigator.serviceWorker.controller) return resolve(true);
      var done = false;
      function finish(v) { if (done) return; done = true; resolve(v); }
      try { navigator.serviceWorker.addEventListener('controllerchange', function () { finish(!!navigator.serviceWorker.controller); }, { once: true }); } catch (_) {}
      try { navigator.serviceWorker.ready.then(function () { if (navigator.serviceWorker.controller) finish(true); }).catch(function () {}); } catch (_) {}
      setTimeout(function () { finish(!!navigator.serviceWorker.controller); }, timeoutMs);
    });
  }

  async function loadLocalWasm(imports) {
    var hasController = await waitForController(2500);
    if (!hasController) return null;
    var res = await fetch('/nxrt_lifted_boot.wasm', { credentials: 'same-origin' });
    if (!res.ok) { try { await res.body?.cancel(); } catch (_) {} return null; }
    var bytes = await res.arrayBuffer();
    return await WebAssembly.instantiate(bytes, imports);
  }

  async function fetchParts(pack) {
    var rt = pack.runtime;
    if (!rt || !(rt.parts > 0) || !(rt.bytes > 0) || !(rt.partBytes > 0) || !rt.partPrefix) throw new Error('runtime manifest missing');
    var total = new Uint8Array(rt.bytes);
    var base = location.origin + (rt.assetDir || '/runtime') + '/';
    var next = 0;
    async function worker() {
      for (;;) {
        var i = next++;
        if (i >= rt.parts) return;
        var url = base + rt.partPrefix + String(i).padStart(2, '0');
        var res = await fetch(url, { credentials: 'same-origin', cache: 'force-cache' });
        if (!res.ok) throw new Error('runtime part ' + i + ' HTTP ' + res.status);
        var buf = new Uint8Array(await res.arrayBuffer());
        var at = i * rt.partBytes;
        var expect = Math.min(rt.bytes, at + rt.partBytes) - at;
        if (buf.byteLength !== expect) throw new Error('runtime part ' + i + ' size ' + buf.byteLength + ' != ' + expect);
        total.set(buf, at);
      }
    }
    var jobs = [];
    for (var k = 0; k < Math.min(6, rt.parts); k++) jobs.push(worker());
    await Promise.all(jobs);
    return total;
  }

  Module.instantiateWasm = function (imports, successCallback) {
    (async function () {
      var pack = null;
      try {
        var pres = await fetch('/emblem-pack.json', { cache: 'no-store', credentials: 'same-origin' });
        if (pres.ok) pack = await pres.json();
      } catch (_) { pack = null; }
      var localState = 'none';
      if (!isStreamQuery() && pack) localState = await localArchiveState(pack);
      if (localState === 'full') {
        try {
          var lr = await loadLocalWasm(imports);
          if (lr) { successCallback(lr.instance, lr.module); return; }
        } catch (e) {
          console.warn('NX local wasm load failed, falling back to runtime parts: ' + ((e && e.message) || e));
        }
      }
      if (pack && pack.runtime && pack.runtime.parts) {
        try {
          var bytes = await fetchParts(pack);
          var r = await WebAssembly.instantiate(bytes, imports);
          successCallback(r.instance, r.module);
          return;
        } catch (e) {
          if (localState === 'zip') {
            console.warn('NX runtime parts load failed, falling back to the local archive wasm: ' + ((e && e.message) || e));
            try {
              var lr2 = await loadLocalWasm(imports);
              if (lr2) { successCallback(lr2.instance, lr2.module); return; }
            } catch (e2) { console.warn('NX local archive wasm failed too: ' + ((e2 && e2.message) || e2)); }
          }
          throw e;
        }
      }
      // No staged runtime parts (older deployment): legacy single-file fetch.
      var res = await fetch('nxrt_lifted_boot.wasm', { credentials: 'same-origin' });
      if (!res.ok) throw new Error('wasm HTTP ' + res.status);
      var legacyBytes = await res.arrayBuffer();
      var legacy = await WebAssembly.instantiate(legacyBytes, imports);
      successCallback(legacy.instance, legacy.module);
    })().catch(function (error) {
      console.error('NX wasm load failed: ' + ((error && error.stack) || error));
      try { if (typeof abort === 'function') abort(error); } catch (_) {}
    });
    return {};
  };
})();
