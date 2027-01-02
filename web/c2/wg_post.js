// C2 WebGPU post-js: runs after Emscripten's generated JS in the main pthread worker.
// Delay the worker's Emscripten messages (CMD_LOAD/CMD_RUN) until the WebGPU device created
// by wg_pre.js is ready, then expose JS helpers the C++ backend calls synchronously.
// (emdawnwebgpu's emscripten_webgpu_get_device() passes a Number 0 to wasm64 exports expecting
// BigInt in importJsDevice(), so we import the device/queue/adapter ourselves with 0n.)
// Diagnostic: surface uncaught worker exceptions with their JS/wasm stack (emscripten's default
// worker.onerror only reports filename:line:message, which hides the failing wasm function).
if (typeof self !== 'undefined' && typeof WorkerGlobalScope !== 'undefined' && self instanceof WorkerGlobalScope) {
  self.addEventListener('error', function (ev) {
    try {
      var msg = 'WORKERERR name=' + String(self.name || '') + ' msg=' + String(ev.message || '') +
        ' at ' + String(ev.filename || '') + ':' + ev.lineno + ':' + ev.colno;
      if (ev.error && ev.error.stack) msg += '\nSTACK ' + ev.error.stack;
      if (typeof Module !== 'undefined' && Module.printErr) Module.printErr(msg);
      else console.error(msg);
    } catch (_) {}
  });
}
(function () {
  if (typeof self === 'undefined' || !self.__nxWgReady) return;
  if (typeof Module === 'undefined') return;
  var orig = self.onmessage;
  self.onmessage = function (e) {
    self.__nxWgReady.then(function (device) {
      Module.__nxWgCanvasFormat = self.__nxWgCanvasFormat || 'bgra8unorm';
      Module.__nxWgImportDevice = function () {
        if (!self.__nxWgDevicePtr) {
          var queuePtr = _emwgpuCreateQueue(0n);
          var devicePtr = _emwgpuCreateDevice(0n, queuePtr);
          WebGPU.Internals.jsObjects[queuePtr] = device.queue;
          WebGPU.Internals.jsObjects[devicePtr] = device;
          self.__nxWgQueuePtr = queuePtr;
          self.__nxWgDevicePtr = devicePtr;
        }
        return self.__nxWgDevicePtr;
      };
      Module.__nxWgImportAdapter = function () {
        if (!self.__nxWgAdapterPtr) {
          var p = WebGPU.importJsAdapter(self.__nxWgAdapter, 0n);
          self.__nxWgAdapterPtr = p;
        }
        return self.__nxWgAdapterPtr;
      };
      orig.call(self, e);
    }, function (err) {
      console.error('NXWG ready failed: ' + err);
      orig.call(self, e);
    });
  };
})();
