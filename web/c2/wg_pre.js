// C2 WebGPU pre-js: runs before Emscripten's generated JS in both the page and pthread workers.
// The main pthread worker (the first Worker the page creates under PROXY_TO_PTHREAD) is tagged
// with #nxwgpu=1 so it can create a WebGPU device before wasm main() starts; the other pthread
// workers (game threads, audio, ...) never touch WebGPU.
(function () {
  var isWorker = (typeof self !== 'undefined' && typeof WorkerGlobalScope !== 'undefined' &&
                  self instanceof WorkerGlobalScope);
  if (!isWorker) {
    // In presenter mode (boot_shell) the page owns the canvas/WebGPU context; do not preinit WebGPU
    // or tag the first pthread worker (the wasm main worker never returns to its JS event loop, so
    // its Direct WebGPU canvas swaps cannot commit; web/c2/presenter.js presents instead).
    if (window.__NxUsePresenter) return;
    // Tag the first worker only: under -sPROXY_TO_PTHREAD that is the worker running main().
    if (typeof window !== 'undefined' && typeof window.Worker === 'function') {
      var OrigWorker = window.Worker;
      var tagged = false;
      var NxWorker = function (url, opts) {
        var u = String(url);
        if (!tagged) {
          tagged = true;
          u += (u.indexOf('#') >= 0 ? '&' : '#') + 'nxwgpu=1';
        }
        return new OrigWorker(u, opts);
      };
      NxWorker.prototype = OrigWorker.prototype;
      window.Worker = NxWorker;
    }
    return;
  }
  if (String(self.location.hash || '').indexOf('nxwgpu=1') < 0) return;
  if (self.__nxWgReady) return;
  self.__nxWgState = { ready: false, error: null };
  self.__nxWgReady = (async function () {
    if (!navigator.gpu) throw new Error('navigator.gpu unavailable');
    var adapter = await navigator.gpu.requestAdapter({ powerPreference: 'high-performance' });
    if (!adapter) throw new Error('navigator.gpu.requestAdapter returned null');
    var device = await adapter.requestDevice({ label: 'nxrt-webgpu' });
    device.addEventListener('uncapturederror', function (e) {
      console.error('NXWG uncaptured error: ' + ((e.error && e.error.message) || e.error));
    });
    device.lost.then(function (info) {
      console.error('NXWG device lost: ' + (info && info.message));
    });
    self.__nxWgAdapter = adapter;
    self.__nxWgDevice = device;
    self.__nxWgCanvasFormat = navigator.gpu.getPreferredCanvasFormat();
    self.__nxWgState.ready = true;
    return device;
  })().catch(function (e) {
    self.__nxWgState.error = String((e && e.message) || e);
    console.error('NXWG preinit failed: ' + self.__nxWgState.error);
    throw e;
  });
})();
