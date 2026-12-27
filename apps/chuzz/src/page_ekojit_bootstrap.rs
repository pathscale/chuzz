//! JavaScript surface layered over the owner-local Ekojit host intrinsics.
//!
//! Keep this source in the page realm: callbacks passed to the `__chuzz*`
//! functions are retained by the document host and are delivered during its
//! normal poll. No second realm or synthetic host object is created here.

use std::sync::{Arc, OnceLock};

use blitz_script_ekojit::{EkojitDocument, PageSource};

#[path = "page_ekojit_canvas2d.rs"]
mod canvas2d;

const LAZY_BOOTSTRAPS: &[(&str, &str)] = &[
    (
        "environment",
        r#"(function (g) {
        var locks = g.navigator && g.navigator.locks;
        var clipboard = g.navigator && g.navigator.clipboard;
        var nav = __chuzzBrowserEnvironment();
        var meta = nav.__chuzzUaHints;
        delete nav.__chuzzUaHints;
        nav.javaEnabled = function () { return false; };
        if (Array.isArray(nav.languages) && typeof Object.freeze === 'function') {
          Object.freeze(nav.languages);
        }
        if (meta) {
          if (Array.isArray(meta.brands) && typeof Object.freeze === 'function') {
            for (var b = 0; b < meta.brands.length; b++) Object.freeze(meta.brands[b]);
            Object.freeze(meta.brands);
          }
          nav.userAgentData = {
            brands: meta.brands,
            mobile: false,
            platform: meta.platform,
            toJSON: function () {
              return { brands: meta.brands, mobile: false, platform: meta.platform };
            },
            getHighEntropyValues: function (hints) {
              var out = {
                brands: meta.brands.map(function (item) { return { brand: item.brand, version: item.version }; }),
                mobile: false,
                platform: meta.platform
              };
              var list = Array.isArray(hints) ? hints : [];
              for (var i = 0; i < list.length; i++) {
                var h = String(list[i]);
                if (h === 'architecture') out.architecture = meta.architecture;
                else if (h === 'bitness') out.bitness = meta.bitness;
                else if (h === 'fullVersionList') {
                  out.fullVersionList = meta.fullVersionList.map(function (item) {
                    return { brand: item.brand, version: item.version };
                  });
                } else if (h === 'model') out.model = '';
                else if (h === 'platformVersion') out.platformVersion = meta.platformVersion;
                else if (h === 'uaFullVersion') out.uaFullVersion = meta.uaFullVersion;
                else if (h === 'wow64') out.wow64 = false;
                else if (h === 'formFactors') out.formFactors = ['Desktop'];
              }
              return Promise.resolve(out);
            }
          };
        }
        if (locks) nav.locks = locks;
        if (clipboard) {
          nav.clipboard = clipboard;
        } else {
          var clipboardText = '';
          nav.clipboard = {
            writeText: function (text) {
              clipboardText = String(text == null ? '' : text);
              return Promise.resolve(undefined);
            },
            readText: function () {
              return Promise.resolve(clipboardText);
            }
          };
        }
        g.navigator = nav;
        // A frame's parent and top are set by the channel install; a top-level
        // window is its own.
        if (!g.parent || g.parent === g) { g.top = g; g.parent = g; }
    })(globalThis);"#,
    ),
    (
        "websocket",
        r#"(function (g) {
  'use strict';
  // Socket events are delivered by the registered page callback. Native host
  // transport currently accepts text messages; binary send is rejected clearly.
  if (typeof __chuzzWsConnect === 'function' && typeof __chuzzWsSubscribe === 'function') {
    var sockets = new Map(), nextSocket = 1;
    function WebSocket(url, protocols) {
      if (this == null || this === g) { throw new TypeError("Failed to construct 'WebSocket': use new"); }
      var rawUrl = String(url);
      if (rawUrl.indexOf("wss:") === 0) { rawUrl = "https:" + rawUrl.slice(4); }
      else if (rawUrl.indexOf("ws:") === 0) { rawUrl = "http:" + rawUrl.slice(3); }
      var normalizedUrl = new URL(rawUrl, g.location && g.location.href || undefined).href;
      this.url = normalizedUrl.indexOf("https:") === 0 ? "wss:" + normalizedUrl.slice(6) : normalizedUrl.indexOf("http:") === 0 ? "ws:" + normalizedUrl.slice(5) : normalizedUrl;
      this.protocol = ''; this.extensions = ''; this.binaryType = 'blob'; this.bufferedAmount = 0;
      this.readyState = WebSocket.CONNECTING; this.onopen = this.onmessage = this.onerror = this.onclose = null;
      this._listeners = Object.create(null); this._id = nextSocket++; sockets.set(this._id, this);
      var socket = this;
      __chuzzWsSubscribe(this._id, function (event) {
        if (event.type === 'open') { socket.protocol = event.protocol || ''; socket.readyState = 1; socket.dispatchEvent({ type: 'open' }); }
        else if (event.type === 'message') { socket.dispatchEvent({ type: 'message', data: event.data }); }
        else if (event.type === 'error') { socket.dispatchEvent({ type: 'error', message: event.message }); }
        else if (event.type === 'close') { socket.readyState = 3; socket.dispatchEvent({ type: 'close', code: event.code || 1000, reason: event.reason || '', wasClean: true }); sockets.delete(socket._id); }
      });
      __chuzzWsConnect(this._id, this.url, protocols == null ? [] : (Array.isArray(protocols) ? protocols.map(String) : [String(protocols)]));
    }
    WebSocket.CONNECTING = 0; WebSocket.OPEN = 1; WebSocket.CLOSING = 2; WebSocket.CLOSED = 3;
    WebSocket.prototype = {};
    WebSocket.prototype.constructor = WebSocket;
    WebSocket.prototype.addEventListener = function (name, callback) { (this._listeners[name] || (this._listeners[name] = [])).push(callback); };
    WebSocket.prototype.removeEventListener = function (name, callback) { var list = this._listeners[name] || []; this._listeners[name] = list.filter(function (item) { return item !== callback; }); };
    WebSocket.prototype.dispatchEvent = function (event) {
      var list = (this._listeners[event.type] || []).slice(); event.target = this;
      list.forEach(function (callback) { if (typeof callback === 'function') { callback.call(this, event); } else if (callback && callback.handleEvent) { callback.handleEvent(event); } }, this);
      var handler = this['on' + event.type]; if (typeof handler === 'function') { handler.call(this, event); }
      return true;
    };
    WebSocket.prototype.send = function (data) {
      if (this.readyState !== WebSocket.OPEN) { throw new Error('WebSocket is not open'); }
      if (typeof data !== 'string') { throw new TypeError('binary WebSocket send is not supported by this host'); }
      __chuzzWsSend(this._id, data);
    };
    WebSocket.prototype.close = function (code, reason) {
      if (this.readyState >= WebSocket.CLOSING) { return; }
      this.readyState = WebSocket.CLOSING; __chuzzWsClose(this._id, code == null ? null : code);
    };
    g.WebSocket = WebSocket;
  }
})(globalThis);"#,
    ),
    (
        "media",
        r#"(function (g) {
  'use strict';
  // The native host owns capture sources and track state. Keep the JS objects
  // as views over those host handles so stop/settings/enabled stay authoritative.
  if (typeof __chuzzMediaControl === 'function') {
    var mediaTracks = Object.create(null), mediaDeviceListeners = [];
    var mediaDevices = { ondevicechange: null };
    mediaDevices.addEventListener = function (type, callback) { if (type === 'devicechange') { mediaDeviceListeners.push(callback); } };
    mediaDevices.removeEventListener = function (type, callback) { if (type === 'devicechange') { mediaDeviceListeners = mediaDeviceListeners.filter(function (item) { return item !== callback; }); } };
    mediaDevices.dispatchEvent = function (event) { event.target = mediaDevices; mediaDeviceListeners.slice().forEach(function (callback) { callback.call(mediaDevices, event); }); if (typeof mediaDevices.ondevicechange === 'function') { mediaDevices.ondevicechange.call(mediaDevices, event); } return true; };
    function dispatchMediaUpdates(updates) {
      if (!updates) { return; }
      (updates.tracks || []).forEach(function (descriptor) {
        var track = mediaTracks[descriptor.handle];
        if (!track) { return; }
        var wasEnded = track.readyState === 'ended';
        track._enabled = descriptor.enabled; track.muted = descriptor.muted; track.readyState = descriptor.readyState;
        if (!wasEnded && track.readyState === 'ended') {
          var event = { type: 'ended', target: track };
          (track._listeners.ended || []).slice().forEach(function (callback) { callback.call(track, event); });
          if (typeof track.onended === 'function') { track.onended.call(track, event); }
        }
      });
      if (updates.devicechange) { mediaDevices.dispatchEvent({ type: 'devicechange' }); }
    }
    function mediaCall(command) {
      var result = JSON.parse(__chuzzMediaControl(JSON.stringify(command)));
      dispatchMediaUpdates(result && result.updates);
      if (!result.ok) { var detail = result.error || {}; var error = new Error(detail.message || String(detail)); error.name = detail.name || 'NotSupportedError'; if (detail.constraint) { error.constraint = detail.constraint; } throw error; }
      return result.value;
    }
    function MediaStreamTrack(descriptor) {
      this.id = descriptor.id; this.kind = descriptor.kind; this.label = descriptor.label;
      this._enabled = descriptor.enabled; this.muted = descriptor.muted;
      this.readyState = descriptor.readyState; this._handle = descriptor.handle;
      this.onended = null; this._listeners = Object.create(null);
      mediaTracks[this._handle] = this;
    }
    Object.defineProperty(MediaStreamTrack.prototype, 'enabled', { get: function () { return this._enabled; }, set: function (value) { this._enabled = !!value; if (this.readyState !== 'ended') { mediaCall({ op: 'enabled', handle: this._handle, value: this._enabled }); } } });
    MediaStreamTrack.prototype.addEventListener = function (type, callback) { (this._listeners[type] || (this._listeners[type] = [])).push(callback); };
    MediaStreamTrack.prototype.removeEventListener = function (type, callback) { var list = this._listeners[type] || []; this._listeners[type] = list.filter(function (item) { return item !== callback; }); };
    MediaStreamTrack.prototype.getSettings = function () { return mediaCall({ op: 'describe', handle: this._handle }).settings; };
    MediaStreamTrack.prototype.getConstraints = function () { return mediaCall({ op: 'describe', handle: this._handle }).constraints; };
    MediaStreamTrack.prototype.getCapabilities = function () { return mediaCall({ op: 'describe', handle: this._handle }).capabilities; };
    MediaStreamTrack.prototype.stop = function () { if (this.readyState === 'ended') { return; } mediaCall({ op: 'stop', handle: this._handle }); this.readyState = 'ended'; };
    MediaStreamTrack.prototype.applyConstraints = function (constraints) { var self = this; try { var info = mediaCall({ op: 'apply', handle: this._handle, constraints: constraints || {} }); self.enabled = info.enabled; self.muted = info.muted; self.readyState = info.readyState; return Promise.resolve(); } catch (error) { return Promise.reject(error); } };
    MediaStreamTrack.prototype.clone = function () { return new MediaStreamTrack(mediaCall({ op: 'clone', handle: this._handle })); };
    function MediaStream(tracks) { this.id = 'chuzz-stream-' + String(Date.now()); this._tracks = tracks || []; }
    MediaStream.prototype.getTracks = function () { return this._tracks.slice(); };
    MediaStream.prototype.getAudioTracks = function () { return this._tracks.filter(function (track) { return track.kind === 'audio'; }); };
    MediaStream.prototype.getVideoTracks = function () { return this._tracks.filter(function (track) { return track.kind === 'video'; }); };
    MediaStream.prototype.getTrackById = function (id) { return this._tracks.filter(function (track) { return track.id === id; })[0] || null; };
    MediaStream.prototype.addTrack = function (track) { if (this._tracks.indexOf(track) < 0) { this._tracks.push(track); } };
    MediaStream.prototype.removeTrack = function (track) { this._tracks = this._tracks.filter(function (item) { return item !== track; }); };
    mediaDevices.enumerateDevices = function () {
        try { return Promise.resolve(mediaCall({ op: 'enumerate' })); }
        catch (error) { return Promise.reject(error); }
      };
    mediaDevices.getUserMedia = function (constraints) {
        try { return Promise.resolve(new MediaStream(mediaCall({ op: 'acquire', constraints: constraints || {} }).map(function (item) { return new MediaStreamTrack(item); }))); }
        catch (error) { return Promise.reject(error); }
    };
    if (typeof __chuzzMediaSubscribe === 'function') { __chuzzMediaSubscribe(function (updates) { dispatchMediaUpdates(updates); }); }
    g.navigator.mediaDevices = mediaDevices;
    g.MediaStream = MediaStream; g.MediaStreamTrack = MediaStreamTrack;
  }
})(globalThis);"#,
    ),
    (
        "webgpu",
        r#"(function (g) {
  'use strict';
  // WebGPU transport uses the same command envelope as the native bridge.
  // Every asynchronous reply is correlated with its request id in this realm.
  if (typeof __chuzzGpuSend === 'function' && typeof __chuzzGpuSubscribe === 'function') {
    var gpuNext = 1, gpuPending = new Map(), gpuHandles = 1, gpuDevices = Object.create(null);
    var gpuResourceGuard = Symbol();
    function GPUError(message) {
      Object.defineProperty(this, "message", { value: String(message), enumerable: true });
    }
    function GPUValidationError(message) { GPUError.call(this, message); }
    function GPUOutOfMemoryError(message) { GPUError.call(this, message); }
    function GPUInternalError(message) { GPUError.call(this, message); }
    [GPUValidationError, GPUOutOfMemoryError, GPUInternalError].forEach(function (ctor) {
      ctor.prototype = Object.create(GPUError.prototype, { constructor: { value: ctor, writable: true, configurable: true } });
    });
    g.GPUError = GPUError; g.GPUValidationError = GPUValidationError;
    g.GPUOutOfMemoryError = GPUOutOfMemoryError; g.GPUInternalError = GPUInternalError;
    function gpuErrorValue(detail) {
      if (detail === null || detail === undefined) { return null; }
      var ctor = detail.kind === "out-of-memory" ? GPUOutOfMemoryError : detail.kind === "internal" ? GPUInternalError : GPUValidationError;
      return new ctor(detail.message === undefined ? String(detail) : detail.message);
    }
    function gpuSend(request, fire, uploads, guards, withGuard) {
      var id = gpuNext++, device = request.device || 0;
      request.id = id;
      if (request.webgpu === 'command') { request.fire = !!fire; }
      var promise = fire ? null : new Promise(function (resolve, reject) { gpuPending.set(id, { resolve: resolve, reject: reject }); });
      try {
        // Keep opaque resource guards rooted until the native command is admitted.
        var guard = guards && guards.length
          ? __chuzzGpuSend(request, uploads || [], guards)
          : __chuzzGpuSend(request, uploads || []);
      } catch (error) { if (error && /limit/.test(error.message)) { error = new Error(error.message + ' (webgpu ' + request.webgpu + (request.command ? ' ' + request.command.op : '') + ')'); } if (promise) { var pending = gpuPending.get(id); gpuPending.delete(id); pending.reject(error); } throw error; }
      if (fire) { return guard; }
      return withGuard ? { promise: promise, guard: guard } : promise;
    }
    __chuzzGpuSubscribe(function (kind, id, value) {
      if (kind === 'event') {
        var device = gpuDevices[id];
        if (!device || !value) { return; }
        if (value.type === 'lost') {
          device._lostResolve({ reason: value.reason || 'unknown', message: value.message || '' });
          device._listeners.deviceLost.slice().forEach(function (callback) { callback.call(device, { type: 'deviceLost', target: device, reason: value.reason || 'unknown', message: value.message || '' }); });
        } else if (value.type === 'error') {
          var detail = value.error || {};
          device.dispatchEvent({ type: 'uncapturederror', error: gpuErrorValue(detail) });
        }
        return;
      }
      if (kind !== 'reply') { return; }
      var pending = gpuPending.get(id); if (!pending) { return; }
      gpuPending.delete(id);
      if (value && value.ok) { pending.resolve(value.value); }
      else { pending.reject(new Error(value && value.error || 'WebGPU operation failed')); }
    });
    function gpuCommand(device, op, handle, args, fire, uploads, guards, withGuard) {
      return gpuSend({ webgpu: 'command', device: device, command: { op: op, handle: handle || 0, args: gpuSerialize(args || {}) } }, fire, uploads, guards, withGuard);
    }
    // Pass commands consist only of normalized scalar values and owned arrays.
    // The native bridge snapshots the batch synchronously. Do not recursively
    // rebuild these internal records through the generic descriptor walker.
    function gpuStageCommands(device, encoder, commands) {
      return gpuSend({ webgpu: "command", device: device, command: {
        op: "stageCommands", handle: 0, args: { encoder: encoder, commands: commands }
      } }, true);
    }
    function gpuUpload(bytes, offset, length) {
      if (typeof __chuzzGpuPutBytes !== 'function') { throw new TypeError('WebGPU byte upload bridge is unavailable'); }
      return __chuzzGpuPutBytes(bytes.buffer, bytes.byteOffset + offset, length);
    }
    function gpuExtent(value) {
      if (Array.isArray(value)) { return [Number(value[0]), Number(value[1]), value.length > 2 ? Number(value[2]) : 1]; }
      if (value && typeof value === 'object') { return [Number(value.width), Number(value.height == null ? 1 : value.height), Number(value.depthOrArrayLayers == null ? 1 : value.depthOrArrayLayers)]; }
      throw new TypeError('invalid GPU extent');
    }
    function normalizeTextureDescriptor(descriptor) {
      if (!descriptor || typeof descriptor !== 'object' || descriptor.size == null) { return descriptor; }
      var extent = descriptor.size, size;
      if (Array.isArray(extent)) {
        if (extent.length < 1 || extent.length > 3) { return descriptor; }
        size = extent.slice();
        while (size.length < 3) { size.push(1); }
      } else if (typeof extent === 'object') {
        size = [extent.width, extent.height == null ? 1 : extent.height, extent.depthOrArrayLayers == null ? 1 : extent.depthOrArrayLayers];
      } else { return descriptor; }
      var copy = {};
      Object.keys(descriptor).forEach(function (key) { copy[key] = descriptor[key]; });
      copy.size = size;
      if (copy.label === undefined) { copy.label = ''; }
      if (copy.dimension == null) { copy.dimension = '2d'; }
      if (copy.mipLevelCount == null) { copy.mipLevelCount = 1; }
      if (copy.sampleCount == null) { copy.sampleCount = 1; }
      if (copy.viewFormats == null) { copy.viewFormats = []; }
      return copy;
    }
    function descriptorCopy(descriptor) {
      var copy = {};
      if (descriptor && typeof descriptor === 'object') {
        Object.keys(descriptor).forEach(function (key) { copy[key] = descriptor[key]; });
      }
      return copy;
    }
    function normalizeBufferDescriptor(descriptor) {
      var copy = descriptorCopy(descriptor);
      if (copy.label === undefined) { copy.label = ''; }
      if (copy.mappedAtCreation === undefined) { copy.mappedAtCreation = false; }
      return copy;
    }
    function gpuOrigin(value, dimensions) {
      if (value === undefined) { return dimensions === 2 ? [0, 0] : [0, 0, 0]; }
      if (value && typeof value === 'object' && !Array.isArray(value)) {
        return dimensions === 2
          ? [value.x === undefined ? 0 : value.x, value.y === undefined ? 0 : value.y]
          : [value.x === undefined ? 0 : value.x, value.y === undefined ? 0 : value.y, value.z === undefined ? 0 : value.z];
      }
      return value;
    }
    // Descriptors are rebuilt field by field: the host decodes each one with
    // deny_unknown_fields and required members, so a page's spare keys or
    // omitted defaults must never reach it.
    function retainResourceGuard(value, guards) {
      var guard = value[gpuResourceGuard];
      if (guard !== undefined) { guards.push(guard); }
    }
    function gpuHandle(value, kind, guards) {
      var handle = value && value.__gpuHandle;
      if (!value || handle == null) { throw new TypeError(kind + ' is required'); }
      if (guards) { retainResourceGuard(value, guards); }
      return handle;
    }
    function optionalHandle(value, kind, guards) { return value == null ? null : gpuHandle(value, kind, guards); }
    function optionalText(value) { return value == null ? null : String(value); }
    function textOr(value, fallback) { return value === undefined ? fallback : String(value); }
    function numberOr(value, fallback) { return value === undefined || value === null ? fallback : Number(value); }
    function maskOr(value) { return value === undefined || value === null ? 4294967295 : Number(value) >>> 0; }
    function gpuList(value) { return value == null ? [] : Array.prototype.slice.call(value); }
    function gpuColor(value) {
      if (value === undefined || value === null) { return [0, 0, 0, 0]; }
      if (Array.isArray(value) || (typeof value === 'object' && typeof value.length === 'number')) {
        var list = gpuList(value).map(Number);
        if (list.length !== 4) { throw new TypeError('GPUColor requires four components'); }
        return list;
      }
      return [Number(value.r), Number(value.g), Number(value.b), Number(value.a)];
    }
    function blendComponent(value) {
      value = value || {};
      return { operation: textOr(value.operation, 'add'), srcFactor: textOr(value.srcFactor, 'one'), dstFactor: textOr(value.dstFactor, 'zero') };
    }
    function stencilFace(value) {
      value = value || {};
      return { compare: textOr(value.compare, 'always'), failOp: textOr(value.failOp, 'keep'), depthFailOp: textOr(value.depthFailOp, 'keep'), passOp: textOr(value.passOp, 'keep') };
    }
    function shaderStage(stage, kind, guards) {
      if (!stage) { throw new TypeError('GPU ' + kind + ' state is required'); }
      var constants = {};
      if (stage.constants) {
        Object.keys(stage.constants).forEach(function (name) {
          if (stage.constants[name] !== undefined) { constants[name] = Number(stage.constants[name]); }
        });
      }
      var result = { module: gpuHandle(stage.module, 'GPUShaderModule', guards), entryPoint: optionalText(stage.entryPoint), constants: constants };
      if (kind === 'vertex') {
        result.buffers = gpuList(stage.buffers).map(function (layout) {
          if (layout == null) { return { arrayStride: 0, stepMode: 'vertex', attributes: [] }; }
          return {
            arrayStride: Number(layout.arrayStride),
            stepMode: textOr(layout.stepMode, 'vertex'),
            attributes: gpuList(layout.attributes).map(function (attribute) {
              return { format: String(attribute.format), offset: numberOr(attribute.offset, 0), shaderLocation: Number(attribute.shaderLocation) };
            })
          };
        });
      }
      if (kind === 'fragment') {
        result.targets = gpuList(stage.targets).map(function (target) {
          if (target == null) { return null; }
          return {
            format: String(target.format),
            blend: target.blend ? { color: blendComponent(target.blend.color), alpha: blendComponent(target.blend.alpha) } : null,
            writeMask: target.writeMask == null ? 15 : Number(target.writeMask)
          };
        });
      }
      return result;
    }
    function pipelineLayout(layout, guards) { return layout == null || layout === 'auto' ? null : gpuHandle(layout, 'GPUPipelineLayout', guards); }
    function renderPipelineDescriptor(descriptor, guards) {
      descriptor = descriptor || {};
      var primitive = descriptor.primitive || {}, samples = descriptor.multisample || {}, depth = descriptor.depthStencil;
      return {
        label: textOr(descriptor.label, ''),
        layout: pipelineLayout(descriptor.layout, guards),
        vertex: shaderStage(descriptor.vertex, 'vertex', guards),
        fragment: descriptor.fragment == null ? null : shaderStage(descriptor.fragment, 'fragment', guards),
        primitive: {
          topology: textOr(primitive.topology, 'triangle-list'),
          stripIndexFormat: optionalText(primitive.stripIndexFormat),
          frontFace: textOr(primitive.frontFace, 'ccw'),
          cullMode: primitive.cullMode == null || primitive.cullMode === 'none' ? null : String(primitive.cullMode),
          unclippedDepth: !!primitive.unclippedDepth
        },
        depthStencil: depth == null ? null : {
          format: String(depth.format),
          depthWriteEnabled: depth.depthWriteEnabled == null ? null : !!depth.depthWriteEnabled,
          depthCompare: optionalText(depth.depthCompare),
          stencilFront: stencilFace(depth.stencilFront),
          stencilBack: stencilFace(depth.stencilBack),
          stencilReadMask: maskOr(depth.stencilReadMask),
          stencilWriteMask: maskOr(depth.stencilWriteMask),
          depthBias: numberOr(depth.depthBias, 0),
          depthBiasSlopeScale: numberOr(depth.depthBiasSlopeScale, 0),
          depthBiasClamp: numberOr(depth.depthBiasClamp, 0)
        },
        multisample: { count: numberOr(samples.count, 1), mask: maskOr(samples.mask), alphaToCoverageEnabled: !!samples.alphaToCoverageEnabled }
      };
    }
    function computePipelineDescriptor(descriptor, guards) {
      descriptor = descriptor || {};
      return { label: textOr(descriptor.label, ''), layout: pipelineLayout(descriptor.layout, guards), compute: shaderStage(descriptor.compute, 'compute', guards) };
    }
    function bindGroupLayoutDescriptor(descriptor) {
      descriptor = descriptor || {};
      return {
        label: textOr(descriptor.label, ''),
        entries: gpuList(descriptor.entries).map(function (entry) {
          var result = { binding: Number(entry.binding), visibility: Number(entry.visibility) };
          if (entry.buffer) { result.buffer = { type: textOr(entry.buffer.type, 'uniform'), hasDynamicOffset: !!entry.buffer.hasDynamicOffset, minBindingSize: numberOr(entry.buffer.minBindingSize, 0) }; }
          if (entry.sampler) { result.sampler = { type: textOr(entry.sampler.type, 'filtering') }; }
          if (entry.texture) { result.texture = { sampleType: textOr(entry.texture.sampleType, 'float'), viewDimension: textOr(entry.texture.viewDimension, '2d'), multisampled: !!entry.texture.multisampled }; }
          if (entry.storageTexture) { result.storageTexture = { access: textOr(entry.storageTexture.access, 'write-only'), format: String(entry.storageTexture.format), viewDimension: textOr(entry.storageTexture.viewDimension, '2d') }; }
          if (entry.externalTexture) { throw new TypeError('GPUBindGroupLayoutEntry.externalTexture is not implemented in chuzz'); }
          return result;
        })
      };
    }
    function pipelineLayoutDescriptor(descriptor, guards) {
      descriptor = descriptor || {};
      return { label: textOr(descriptor.label, ''), bindGroupLayouts: gpuList(descriptor.bindGroupLayouts).map(function (layout) { return optionalHandle(layout, 'GPUBindGroupLayout', guards); }) };
    }
    function bindGroupDescriptor(descriptor, guards) {
      descriptor = descriptor || {};
      return {
        label: textOr(descriptor.label, ''),
        layout: gpuHandle(descriptor.layout, 'GPUBindGroupLayout', guards),
        entries: gpuList(descriptor.entries).map(function (entry) {
          var resource = entry.resource, binding;
          if (resource && resource.__gpuKind === 'GPUSampler') {
            retainResourceGuard(resource, guards);
            binding = { kind: 'sampler', handle: resource.__gpuHandle };
          } else if (resource && resource.__gpuKind === 'GPUTextureView') { binding = { kind: 'view', handle: resource.__gpuHandle }; }
          else if (resource && resource.__gpuKind === 'GPUBuffer') { binding = { kind: 'buffer', handle: resource.__gpuHandle, offset: 0, size: null }; }
          else if (resource && resource.buffer) { binding = { kind: 'buffer', handle: gpuHandle(resource.buffer, 'GPUBuffer'), offset: numberOr(resource.offset, 0), size: resource.size == null ? null : Number(resource.size) }; }
          else { throw new TypeError('unsupported GPUBindGroupEntry.resource'); }
          return { binding: Number(entry.binding), resource: binding };
        })
      };
    }
    function shaderDescriptor(descriptor) {
      descriptor = descriptor || {};
      if (descriptor.code === undefined) { throw new TypeError('GPUShaderModuleDescriptor.code is required'); }
      return { label: textOr(descriptor.label, ''), code: String(descriptor.code) };
    }
    function textureDescriptor(descriptor) {
      var normalized = normalizeTextureDescriptor(descriptor || {});
      return {
        label: textOr(normalized.label, ''), size: normalized.size, mipLevelCount: numberOr(normalized.mipLevelCount, 1),
        sampleCount: numberOr(normalized.sampleCount, 1), dimension: textOr(normalized.dimension, '2d'),
        format: String(normalized.format), usage: Number(normalized.usage), viewFormats: gpuList(normalized.viewFormats).map(String)
      };
    }
    function pickDefined(source, names) {
      var result = {};
      if (source) { names.forEach(function (name) { if (source[name] !== undefined && source[name] !== null) { result[name] = source[name]; } }); }
      return result;
    }
    function viewDescriptor(descriptor) {
      return pickDefined(descriptor, ['label', 'format', 'dimension', 'aspect', 'baseMipLevel', 'mipLevelCount', 'baseArrayLayer', 'arrayLayerCount']);
    }
    function samplerDescriptor(descriptor) {
      return pickDefined(descriptor, ['label', 'addressModeU', 'addressModeV', 'addressModeW', 'magFilter', 'minFilter', 'mipmapFilter', 'lodMinClamp', 'lodMaxClamp', 'compare', 'maxAnisotropy']);
    }
    function textureCopy(copy) {
      copy = copy || {};
      return { texture: gpuHandle(copy.texture, 'GPUTexture'), mipLevel: numberOr(copy.mipLevel, 0), origin: gpuOrigin(copy.origin, 3), aspect: textOr(copy.aspect, 'all') };
    }
    function bufferCopy(copy) {
      copy = copy || {};
      return { buffer: gpuHandle(copy.buffer, 'GPUBuffer'), offset: numberOr(copy.offset, 0), bytesPerRow: copy.bytesPerRow == null ? null : Number(copy.bytesPerRow), rowsPerImage: copy.rowsPerImage == null ? null : Number(copy.rowsPerImage) };
    }
    function renderPassDescriptor(descriptor) {
      descriptor = descriptor || {};
      var depth = descriptor.depthStencilAttachment;
      return {
        label: textOr(descriptor.label, ''),
        colorAttachments: gpuList(descriptor.colorAttachments).map(function (attachment) {
          if (attachment == null) { return null; }
          return {
            view: gpuHandle(attachment.view, 'GPUTextureView'),
            resolveTarget: optionalHandle(attachment.resolveTarget, 'GPUTextureView'),
            depthSlice: attachment.depthSlice == null ? null : Number(attachment.depthSlice),
            clearValue: gpuColor(attachment.clearValue),
            loadOp: String(attachment.loadOp), storeOp: String(attachment.storeOp)
          };
        }),
        depthStencilAttachment: depth == null ? null : {
          view: gpuHandle(depth.view, 'GPUTextureView'),
          depthClearValue: numberOr(depth.depthClearValue, 0),
          depthLoadOp: optionalText(depth.depthLoadOp), depthStoreOp: optionalText(depth.depthStoreOp),
          depthReadOnly: !!depth.depthReadOnly,
          stencilClearValue: numberOr(depth.stencilClearValue, 0),
          stencilLoadOp: optionalText(depth.stencilLoadOp), stencilStoreOp: optionalText(depth.stencilStoreOp),
          stencilReadOnly: !!depth.stencilReadOnly
        },
        occlusionQuerySet: optionalHandle(descriptor.occlusionQuerySet, 'GPUQuerySet'),
        commands: []
      };
    }
    function gpuSerialize(value) {
      if (value == null || typeof value !== 'object') { return value; }
      if (value.__gpuHandle != null) { return value.__gpuHandle; }
      if (Array.isArray(value)) { return value.map(gpuSerialize); }
      // Decide in the page: the intrinsic would first copy the whole argument graph into host data.
      if (value instanceof ArrayBuffer || ArrayBuffer.isView(value)) { return __chuzzBytesArray(value); }
      var result = {};
      // The descriptor tree is walked frequently by staged draws and pipeline creation.
      // Keep the same key order and property reads without a guest callback per key.
      var keys = Object.keys(value);
      for (var i = 0; i < keys.length; i++) {
        var key = keys[i];
        if (key.indexOf('__gpu') !== 0 && value[key] !== undefined) { result[key] = gpuSerialize(value[key]); }
      }
      return result;
    }
    function gpuObject(kind, device, id, methods, guard) {
      var value = { __gpuKind: kind, __gpuHandle: id, __gpuDevice: device };
      Object.keys(methods).forEach(function (name) { value[name] = methods[name]; });
      if (guard !== undefined) { Object.defineProperty(value, gpuResourceGuard, { value: guard }); }
      return value;
    }
    function features(values) {
      var list = Array.isArray(values) ? values : [];
      var result = { has: function (name) { return list.indexOf(String(name)) >= 0; }, values: function () { return list[Symbol.iterator](); }, keys: function () { return list[Symbol.iterator](); }, entries: function () { return list.map(function (v) { return [v, v]; })[Symbol.iterator](); }, forEach: function (callback, self) { list.forEach(function (item) { callback.call(self, item, item, result); }); }, size: list.length, length: list.length };
      list.forEach(function (item, index) { result[index] = item; });
      if (typeof Symbol === 'function' && Symbol.iterator) { result[Symbol.iterator] = function () { return list[Symbol.iterator](); }; }
      return result;
    }
    // Pipeline creation never waits on the page: the host compiles on the
    // WebGPU worker. The async forms resolve when that compile has finished.
    function asyncPipeline(device, kind, op, build, desc) {
      var descriptor, id, guards = [];
      try { descriptor = build(desc, guards); id = gpuHandles++; }
      catch (error) { return Promise.reject(error); }
      var creation = gpuCommand(device.__gpuHandle, op, id, descriptor, false, undefined, guards, true);
      return creation.promise.then(function () {
        var guard = creation.guard;
        creation.guard = undefined;
        return wrapResource(device, kind, id, descriptor, guard);
      }, function (error) {
        creation.guard = undefined;
        var failure = new Error(error && error.message || 'pipeline creation failed');
        failure.name = 'GPUPipelineError';
        failure.reason = /validation/i.test(String(error && error.message)) ? 'validation' : 'internal';
        throw failure;
      });
    }
    function createDevice(adapter, options) {
      return gpuSend({ webgpu: 'requestDevice', adapter: adapter.__gpuHandle, options: options || {} }).then(function (reply) {
        var id = reply.handle; var device = gpuObject('GPUDevice', id, id, {}); gpuDevices[id] = device;
        device.features = features(reply.features || []); device.limits = reply.limits || {}; device.queue = makeQueue(device);
        device.adapterInfo = adapter.info || {};
        device._listeners = { deviceLost: [], uncapturederror: [] };
        device.lost = new Promise(function (resolve) { device._lostResolve = resolve; });
        device.addEventListener = function (type, callback) { if (device._listeners[type]) { device._listeners[type].push(callback); } };
        device.removeEventListener = function (type, callback) { if (device._listeners[type]) { device._listeners[type] = device._listeners[type].filter(function (item) { return item !== callback; }); } };
        device.dispatchEvent = function (event) { var callbacks = (device._listeners[event.type] || []).slice(); event.target = device; callbacks.forEach(function (callback) { callback.call(device, event); }); var handler = device['on' + event.type]; if (typeof handler === 'function') { handler.call(device, event); } return !event.defaultPrevented; };
        device.createBuffer = function (desc) { return makeResource(device, 'GPUBuffer', 'createBuffer', normalizeBufferDescriptor(desc)); };
        device.createTexture = function (desc) { return makeResource(device, 'GPUTexture', 'createTexture', textureDescriptor(desc)); };
        device.createShaderModule = function (desc) { return makeResource(device, 'GPUShaderModule', 'createShaderModule', shaderDescriptor(desc)); };
        device.createSampler = function (desc) { return makeResource(device, 'GPUSampler', 'createSampler', samplerDescriptor(desc)); };
        device.createBindGroupLayout = function (desc) { return makeResource(device, 'GPUBindGroupLayout', 'createBindGroupLayout', bindGroupLayoutDescriptor(desc)); };
        device.createPipelineLayout = function (desc) {
          var guards = [];
          return makeResource(device, 'GPUPipelineLayout', 'createPipelineLayout', pipelineLayoutDescriptor(desc, guards), guards);
        };
        device.createBindGroup = function (desc) {
          var guards = [];
          return makeResource(device, 'GPUBindGroup', 'createBindGroup', bindGroupDescriptor(desc, guards), guards);
        };
        device.createRenderPipeline = function (desc) {
          var guards = [];
          return makeResource(device, 'GPURenderPipeline', 'createRenderPipeline', renderPipelineDescriptor(desc, guards), guards);
        };
        device.createComputePipeline = function (desc) {
          var guards = [];
          return makeResource(device, 'GPUComputePipeline', 'createComputePipeline', computePipelineDescriptor(desc, guards), guards);
        };
        device.createRenderPipelineAsync = function (desc) { return asyncPipeline(device, 'GPURenderPipeline', 'createRenderPipelineAsync', renderPipelineDescriptor, desc); };
        device.createComputePipelineAsync = function (desc) { return asyncPipeline(device, 'GPUComputePipeline', 'createComputePipelineAsync', computePipelineDescriptor, desc); };
        device.createQuerySet = function (desc) {
          desc = desc || {};
          var querySet = makeResource(device, 'GPUQuerySet', 'createQuerySet', { label: textOr(desc.label, ''), type: String(desc.type), count: Number(desc.count) });
          querySet.type = String(desc.type); querySet.count = Number(desc.count);
          return querySet;
        };
        device.createCommandEncoder = function (desc) { return makeEncoder(device, desc || {}); };
        device.createRenderBundleEncoder = function (desc) { return makeBundleEncoder(device, desc || {}); };
        device.pushErrorScope = function (filter) {
          filter = String(filter);
          if (filter !== 'validation' && filter !== 'out-of-memory' && filter !== 'internal') { throw new TypeError('invalid GPUErrorFilter'); }
          gpuCommand(id, 'pushErrorScope', 0, filter, true);
        };
        device.popErrorScope = function () { return gpuCommand(id, 'popErrorScope', 0, {}, false).then(gpuErrorValue); };
        device.destroy = function () { gpuCommand(id, 'destroy', 0, {}, true); };
        return device;
      });
    }
    function makeResource(device, kind, op, descriptor, guards) {
      var id = gpuHandles++;
      var guard = gpuCommand(device.__gpuHandle, op, id, descriptor || {}, true, undefined, guards);
      return wrapResource(device, kind, id, descriptor, guard);
    }
    function wrapResource(device, kind, id, descriptor, guard) {
      var resource = gpuObject(kind, device.__gpuHandle, id, {}, guard);
      resource.label = descriptor && descriptor.label || '';
      resource.destroy = function () { gpuCommand(device.__gpuHandle, kind === 'GPUBuffer' ? 'destroyBuffer' : kind === 'GPUTexture' ? 'destroyTexture' : kind === 'GPUQuerySet' ? 'destroyQuerySet' : 'destroyResource', id, {}, true); };
      if (kind === 'GPUBuffer') { installBufferMapping(device, resource, id, descriptor); }
      if (kind === 'GPUTexture') {
        resource.width = descriptor.size[0]; resource.height = descriptor.size[1]; resource.depthOrArrayLayers = descriptor.size[2];
        resource.format = descriptor.format; resource.usage = descriptor.usage; resource.dimension = descriptor.dimension;
        resource.mipLevelCount = descriptor.mipLevelCount; resource.sampleCount = descriptor.sampleCount;
        resource.createView = function (view) { var viewId = gpuHandles++; gpuCommand(device.__gpuHandle, 'createView', viewId, { texture: id, descriptor: viewDescriptor(view) }, true); return gpuObject('GPUTextureView', device.__gpuHandle, viewId, {}); };
      }
      if (kind === 'GPUShaderModule') {
        resource.getCompilationInfo = function () {
          var pending = gpuCommand(device.__gpuHandle, 'getCompilationInfo', id, {}, false, undefined, guard === undefined ? undefined : [guard]);
          return pending.then(function (info) { return { messages: info && info.messages || [] }; });
        };
      }
      if (kind === 'GPURenderPipeline' || kind === 'GPUComputePipeline') {
        resource.getBindGroupLayout = function (index) {
          var layout = gpuHandles++;
          var layoutGuard = gpuCommand(device.__gpuHandle, 'getBindGroupLayout', layout, { pipeline: id, kind: kind === 'GPURenderPipeline' ? 'render' : 'compute', index: Number(index) }, true, undefined, guard === undefined ? undefined : [guard]);
          return gpuObject('GPUBindGroupLayout', device.__gpuHandle, layout, {}, layoutGuard);
        };
      }
      return resource;
    }
    // A mapping is an ArrayBuffer the page writes into directly, as
    // getMappedRange returns in browsers. Writable ranges travel to the host
    // with unmap; read mappings are a copy of what the host read back.
    function installBufferMapping(device, resource, id, descriptor) {
      var mapping = null, generation = 0;
      resource.size = descriptor.size; resource.usage = descriptor.usage;
      resource.mapState = 'unmapped';
      if (descriptor.mappedAtCreation) {
        mapping = { buffer: new ArrayBuffer(descriptor.size), offset: 0, writable: true, ranges: [] };
        resource.mapState = 'mapped';
      }
      resource.mapAsync = function (mode, offset, size) {
        if (resource.mapState !== 'unmapped') { return Promise.reject(new TypeError('GPUBuffer is already mapped or mapping')); }
        if (!(Number(mode) & 1)) { return Promise.reject(new TypeError('GPUBuffer.mapAsync WRITE is not implemented in chuzz')); }
        var start = offset == null ? 0 : Number(offset);
        var length = size == null ? descriptor.size - start : Number(size);
        var ticket = ++generation;
        resource.mapState = 'pending';
        return gpuCommand(device.__gpuHandle, 'mapRead', id, { offset: start, size: length }, false).then(function (bytes) {
          if (typeof bytes === 'number' && typeof __chuzzGpuTakeBytes === 'function') { bytes = __chuzzGpuTakeBytes(bytes); }
          if (ticket !== generation) {
            gpuSend({ webgpu: 'command', device: device.__gpuHandle, command: { op: 'unmap', handle: id, args: { ranges: [] } } }, true, []);
            throw new Error('GPUBuffer mapping was aborted by unmap');
          }
          var copy = __chuzzCopyBytes(bytes), backing = new ArrayBuffer(copy.length);
          new Uint8Array(backing).set(copy);
          mapping = { buffer: backing, offset: start, writable: false, ranges: [] };
          resource.mapState = 'mapped';
          return undefined;
        }, function (error) { if (ticket === generation) { resource.mapState = 'unmapped'; } throw error; });
      };
      resource.getMappedRange = function (offset, size) {
        if (resource.mapState !== 'mapped' || mapping == null) { throw new TypeError('GPUBuffer is not mapped'); }
        var end = mapping.offset + mapping.buffer.byteLength;
        var start = offset == null ? mapping.offset : Number(offset);
        var length = size == null ? end - start : Number(size);
        if (!(start >= mapping.offset) || !(length >= 0) || start + length > end || start % 8 || length % 4) { throw new RangeError('GPUBuffer.getMappedRange range is out of bounds or misaligned'); }
        if (mapping.ranges.some(function (range) { return start < range.offset + range.buffer.byteLength && range.offset < start + length; })) {
          throw new TypeError('GPUBuffer.getMappedRange overlaps a range already handed out');
        }
        var local = start - mapping.offset;
        var view = local === 0 && length === mapping.buffer.byteLength ? mapping.buffer : mapping.buffer.slice(local, local + length);
        mapping.ranges.push({ offset: start, buffer: view });
        return view;
      };
      resource.unmap = function () {
        if (resource.mapState === 'pending') { generation++; resource.mapState = 'unmapped'; return; }
        if (mapping == null) { return; }
        var ranges = [], uploads = [];
        try {
          if (mapping.writable) {
            mapping.ranges.forEach(function (range) {
              if (range.buffer.byteLength === 0) { return; }
              var token = putRange({ buffer: range.buffer, offset: 0 }, 0, range.buffer.byteLength);
              uploads.push(token);
              ranges.push({ offset: range.offset, data: token });
            });
          }
        } finally {
          mapping = null;
          resource.mapState = 'unmapped';
        }
        gpuSend({ webgpu: 'command', device: device.__gpuHandle, command: { op: 'unmap', handle: id, args: { ranges: ranges } } }, true, uploads);
      };
    }
    // Upload straight from the caller's bytes: the host copies the selected
    // range synchronously, so no intermediate copies are needed here.
    function byteSource(data) {
      if (data == null) { throw new TypeError('GPU data is required'); }
      if (typeof data.byteLength === 'number' && data.buffer === undefined) { return { buffer: data, offset: 0, length: data.byteLength, element: 1 }; }
      if (data.buffer && typeof data.byteOffset === 'number') {
        var element = data.constructor && data.constructor.name === 'DataView' ? 1 : (data.BYTES_PER_ELEMENT || 1);
        return { buffer: data.buffer, offset: data.byteOffset, length: data.byteLength, element: element };
      }
      var bytes = __chuzzCopyBytes(data);
      return { buffer: bytes.buffer, offset: bytes.byteOffset, length: bytes.byteLength, element: 1 };
    }
    function putRange(source, start, length) {
      // A view: the engine copies exactly its bytes across the boundary, with
      // no intermediate copy in the page heap and never the whole backing buffer.
      return __chuzzGpuPutBytes(new Uint8Array(source.buffer, source.offset + start, length), 0, length);
    }
    function makeQueue(device) {
      var queue = {};
      queue.writeBuffer = function (buffer, offset, data, dataOffset, size) {
        var source = byteSource(data);
        var start = (dataOffset || 0) * source.element, length = size == null ? source.length - start : size * source.element;
        if (start < 0 || length < 0 || start + length > source.length || start % 4 || length % 4) { throw new RangeError('GPUQueue.writeBuffer data range must be in bounds and 4-byte aligned'); }
        var upload = putRange(source, start, length);
        gpuSend({ webgpu: 'command', device: device.__gpuHandle, command: { op: 'writeBuffer', handle: buffer.__gpuHandle, args: { offset: Number(offset || 0), data: upload } } }, true, [upload]);
      };
      queue.writeTexture = function (destination, data, layout, size) {
        var source = byteSource(data);
        var target = textureCopy(destination);
        var extent = gpuExtent(size);
        var offset = layout && layout.offset != null ? Number(layout.offset) : 0;
        var bytesPerRow = layout && layout.bytesPerRow != null ? Number(layout.bytesPerRow) : null;
        var rowsPerImage = layout && layout.rowsPerImage != null ? Number(layout.rowsPerImage) : null;
        var upload = putRange(source, offset, source.length - offset);
        var options = { texture: target.texture, mipLevel: target.mipLevel, origin: target.origin, aspect: target.aspect, data: upload, offset: 0, bytesPerRow: bytesPerRow, rowsPerImage: rowsPerImage, size: extent };
        gpuSend({ webgpu: 'command', device: device.__gpuHandle, command: { op: 'writeTexture', handle: 0, args: options } }, true, [upload]);
      };
      queue.copyExternalImageToTexture = function (source, destination, size) {
        if (!source || !destination || !destination.texture || !size) { throw new TypeError('invalid external image copy arguments'); }
        var image = source.source || source;
        var descriptor = canvas2dBridge.externalSource(image) || image.__gpuImageSource;
        if (!descriptor) { throw new TypeError('external image source is not a native ImageBitmap or 2D canvas'); }
        var target = textureCopy(destination);
        var args = {
          source: descriptor,
          sourceOrigin: gpuOrigin(source.origin, 2),
          flipY: !!source.flipY,
          texture: target.texture,
          mipLevel: target.mipLevel,
          origin: target.origin,
          aspect: target.aspect,
          premultipliedAlpha: !!destination.premultipliedAlpha,
          colorSpace: destination.colorSpace || 'srgb',
          size: gpuExtent(size)
        };
        gpuCommand(device.__gpuHandle, 'copyExternalImageToTexture', 0, args, true);
      };
      queue.submit = function (commands) {
        gpuCommand(device.__gpuHandle, 'submit', 0, gpuList(commands).map(function (command) { return command.__gpuHandle; }), true);
        gpuCanvasContexts.forEach(function (context) {
          if (context.__chuzzDevice === device && context.__chuzzCurrentTexture) {
            context.__chuzzSyncSize();
            if (!context.__chuzzCurrentTexture) { return; }
            gpuCommand(device.__gpuHandle, 'present', context.__chuzzCurrentTexture.__gpuHandle, { canvas: context.__chuzzCanvasHandle, generation: context.__chuzzGeneration }, true);
            context.__chuzzCurrentTexture = null;
          }
        });
      };
      queue.onSubmittedWorkDone = function () { return gpuCommand(device.__gpuHandle, 'onSubmittedWorkDone', 0, {}, false).then(function () { return undefined; }); };
      return queue;
    }
    function noDebug(target) {
      target.insertDebugMarker = function () {}; target.pushDebugGroup = function () {}; target.popDebugGroup = function () {};
    }
    function retainRecordedResource(guards, resource) {
      if (resource == null) { return; }
      var guard = resource[gpuResourceGuard];
      if (guard !== undefined) { guards.set(resource.__gpuHandle, guard); }
    }
    // Commands shared by render passes and render bundles, recorded into `commands`.
    function installDrawCommands(target, record) {
      target.setPipeline = function (pipeline) { record('pipeline', gpuHandle(pipeline, 'GPURenderPipeline'), pipeline); };
      target.setBindGroup = function (index, group, offsets, start, length) {
        var list = gpuList(offsets);
        if (start !== undefined) { list = list.slice(Number(start), Number(start) + (length === undefined ? list.length - Number(start) : Number(length))); }
        record('bindGroup', { index: Number(index), group: optionalHandle(group, 'GPUBindGroup'), offsets: list.map(Number) }, group);
      };
      target.setVertexBuffer = function (slot, buffer, offset, size) {
        if (buffer == null) { throw new TypeError('setVertexBuffer(null) is not implemented in chuzz'); }
        record('vertexBuffer', { slot: Number(slot), buffer: gpuHandle(buffer, 'GPUBuffer'), offset: numberOr(offset, 0), size: size == null ? null : Number(size) });
      };
      target.setIndexBuffer = function (buffer, format, offset, size) {
        record('indexBuffer', { buffer: gpuHandle(buffer, 'GPUBuffer'), format: String(format), offset: numberOr(offset, 0), size: size == null ? null : Number(size) });
      };
      target.draw = function (count, instances, first, firstInstance) {
        record('draw', { count: Number(count), instances: numberOr(instances, 1), first: numberOr(first, 0), firstInstance: numberOr(firstInstance, 0) });
      };
      target.drawIndexed = function (count, instances, first, baseVertex, firstInstance) {
        record('drawIndexed', { count: Number(count), instances: numberOr(instances, 1), first: numberOr(first, 0), baseVertex: numberOr(baseVertex, 0), firstInstance: numberOr(firstInstance, 0) });
      };
      target.drawIndirect = function (buffer, offset) { record('drawIndirect', { buffer: gpuHandle(buffer, 'GPUBuffer'), offset: Number(offset || 0), indexed: false }); };
      target.drawIndexedIndirect = function (buffer, offset) { record('drawIndirect', { buffer: gpuHandle(buffer, 'GPUBuffer'), offset: Number(offset || 0), indexed: true }); };
      noDebug(target);
    }
    function makeEncoder(device, descriptor) {
      var id = gpuHandles++, encoder = gpuObject('GPUCommandEncoder', device.__gpuHandle, id, {}), finished = false, operations = [], open = null, stagedPass = null;
      // Staged command IDs still need their registry entries at finish.
      var resourceGuards = new Map();
      // A long frame goes to the host in bounded messages: operations and pass commands are staged every
      // STAGE_BATCH entries, and finish carries only the rest.
      var STAGE_BATCH = 48;
      function stageOperations() {
        if (operations.length) { gpuCommand(device.__gpuHandle, 'stage', 0, { encoder: id, operations: operations }, true); operations = []; }
      }
      function stagePass(args) {
        if (stagedPass === args) { gpuStageCommands(device.__gpuHandle, id, args.commands); }
        else { stageOperations(); stagedPass = args; }
        args.commands = [];
      }
      gpuCommand(device.__gpuHandle, 'createCommandEncoder', id, { label: textOr(descriptor.label, '') }, true);
      function encode(op, args) {
        if (finished) { throw new TypeError('command encoder is finished'); }
        if (open) { throw new TypeError('a pass is still open on this command encoder'); }
        if (operations.length >= STAGE_BATCH) { stageOperations(); }
        operations.push({ op: op, args: args });
      }
      function beginPass(kind, args) {
        encode(kind, args);
        var pass = gpuObject(kind === 'render' ? 'GPURenderPassEncoder' : 'GPUComputePassEncoder', device.__gpuHandle, gpuHandles++, {}), ended = false;
        open = pass;
        function record(op, values, resource) {
          if (ended) { throw new TypeError('pass has ended'); }
          retainRecordedResource(resourceGuards, resource);
          args.commands.push({ op: op, args: values });
          if (args.commands.length >= STAGE_BATCH) { stagePass(args); }
        }
        pass.end = function () {
          if (ended) { throw new TypeError('pass has ended'); }
          ended = true; open = null;
          if (stagedPass === args) { if (args.commands.length) { gpuStageCommands(device.__gpuHandle, id, args.commands); } stagedPass = null; }
        };
        return { pass: pass, record: record };
      }
      encoder.beginRenderPass = function (desc) {
        var begun = beginPass('render', renderPassDescriptor(desc)), pass = begun.pass, record = begun.record;
        installDrawCommands(pass, record);
        pass.setViewport = function (x, y, width, height, minDepth, maxDepth) { record('viewport', [Number(x), Number(y), Number(width), Number(height), Number(minDepth), Number(maxDepth)]); };
        pass.setScissorRect = function (x, y, width, height) { record('scissor', [Number(x) >>> 0, Number(y) >>> 0, Number(width) >>> 0, Number(height) >>> 0]); };
        pass.setBlendConstant = function (color) { record('blendConstant', gpuColor(color)); };
        pass.setStencilReference = function (reference) { record('stencilReference', Number(reference) >>> 0); };
        pass.beginOcclusionQuery = function (index) { record('beginOcclusionQuery', Number(index)); };
        pass.endOcclusionQuery = function () { record('endOcclusionQuery', null); };
        pass.executeBundles = function (bundles) { record('executeBundles', gpuList(bundles).map(function (bundle) { return gpuHandle(bundle, 'GPURenderBundle'); })); };
        return pass;
      };
      encoder.beginComputePass = function (desc) {
        var begun = beginPass('compute', { label: textOr(desc && desc.label, ''), commands: [] }), pass = begun.pass, record = begun.record;
        pass.setPipeline = function (pipeline) { record('pipeline', gpuHandle(pipeline, 'GPUComputePipeline'), pipeline); };
        pass.setBindGroup = function (index, group, offsets) { record('bindGroup', { index: Number(index), group: optionalHandle(group, 'GPUBindGroup'), offsets: gpuList(offsets).map(Number) }, group); };
        pass.dispatchWorkgroups = function (x, y, z) { record('dispatch', [Number(x), numberOr(y, 1), numberOr(z, 1)]); };
        pass.dispatchWorkgroupsIndirect = function (buffer, offset) { record('dispatchIndirect', { buffer: gpuHandle(buffer, 'GPUBuffer'), offset: Number(offset || 0) }); };
        noDebug(pass);
        return pass;
      };
      encoder.copyBufferToBuffer = function (source, sourceOffset, destination, destinationOffset, size) {
        encode('copyBufferToBuffer', { source: gpuHandle(source, 'GPUBuffer'), sourceOffset: Number(sourceOffset || 0), destination: gpuHandle(destination, 'GPUBuffer'), destinationOffset: Number(destinationOffset || 0), size: size == null ? source.size - Number(sourceOffset || 0) : Number(size) });
      };
      encoder.copyBufferToTexture = function (source, destination, size) { encode('copyBufferToTexture', { source: bufferCopy(source), destination: textureCopy(destination), size: gpuExtent(size) }); };
      encoder.copyTextureToBuffer = function (source, destination, size) { encode('copyTextureToBuffer', { source: textureCopy(source), destination: bufferCopy(destination), size: gpuExtent(size) }); };
      encoder.copyTextureToTexture = function (source, destination, size) { encode('copyTextureToTexture', { source: textureCopy(source), destination: textureCopy(destination), size: gpuExtent(size) }); };
      encoder.clearBuffer = function (buffer, offset, size) { encode('clearBuffer', { buffer: gpuHandle(buffer, 'GPUBuffer'), offset: Number(offset || 0), size: size == null ? null : Number(size) }); };
      encoder.resolveQuerySet = function (querySet, first, count, destination, offset) { encode('resolveQuerySet', { query: gpuHandle(querySet, 'GPUQuerySet'), first: Number(first), count: Number(count), destination: gpuHandle(destination, 'GPUBuffer'), offset: Number(offset || 0) }); };
      noDebug(encoder);
      encoder.finish = function (desc) {
        if (finished) { throw new TypeError('command encoder is finished'); }
        if (open) { throw new TypeError('a pass is still open on this command encoder'); }
        finished = true; var commandId = gpuHandles++;
        try {
          gpuCommand(device.__gpuHandle, 'finish', commandId, { encoder: id, label: textOr(desc && desc.label, textOr(descriptor.label, '')), operations: operations }, true);
        } finally {
          // The map owns each guard through native admission. Drops queue after finish.
          resourceGuards.clear();
          resourceGuards = null;
        }
        return gpuObject('GPUCommandBuffer', device.__gpuHandle, commandId, {});
      };
      return encoder;
    }
    function makeBundleEncoder(device, descriptor) {
      var id = gpuHandles++, commands = [], finished = false, resourceGuards = new Map();
      gpuCommand(device.__gpuHandle, 'createRenderBundleEncoder', id, {
        label: textOr(descriptor.label, ''),
        colorFormats: gpuList(descriptor.colorFormats).map(function (format) { return format == null ? null : String(format); }),
        depthStencilFormat: optionalText(descriptor.depthStencilFormat),
        sampleCount: numberOr(descriptor.sampleCount, 1),
        depthReadOnly: !!descriptor.depthReadOnly,
        stencilReadOnly: !!descriptor.stencilReadOnly
      }, true);
      var encoder = gpuObject('GPURenderBundleEncoder', device.__gpuHandle, id, {});
      installDrawCommands(encoder, function (op, values, resource) {
        if (finished) { throw new TypeError('render bundle encoder is finished'); }
        retainRecordedResource(resourceGuards, resource);
        commands.push({ op: op, args: values });
      });
      encoder.finish = function (desc) {
        if (finished) { throw new TypeError('render bundle encoder is finished'); }
        finished = true; var bundleId = gpuHandles++;
        try {
          gpuCommand(device.__gpuHandle, 'finishRenderBundle', bundleId, { encoder: id, label: textOr(desc && desc.label, ''), commands: commands }, true);
        } finally {
          resourceGuards.clear();
          resourceGuards = null;
        }
        return gpuObject('GPURenderBundle', device.__gpuHandle, bundleId, {});
      };
      return encoder;
    }
    var gpuCanvasContexts = [];
    function canvasDimension(canvas, name, defaultValue) {
      var property = canvas && canvas[name];
      if (typeof property === 'number' && Number.isFinite(property) && property >= 0) { return Math.min(4294967295, Math.floor(property)); }
      if (canvas && typeof canvas.getAttribute === 'function') {
        var raw = canvas.getAttribute(name);
        if (raw != null) {
          raw = String(raw).replace(/^\s+|\s+$/g, '');
          if (raw === '') { return defaultValue; }
          var reflected = Number(raw);
          if (Number.isFinite(reflected) && reflected >= 0) { return Math.min(4294967295, Math.floor(reflected)); }
          return defaultValue;
        }
      }
      return defaultValue;
    }
    function canvasBufferSize(canvas, context) {
      var width = context && context.__chuzzCanvasWidth != null
        ? Number(context.__chuzzCanvasWidth) : canvasDimension(canvas, 'width', 300);
      var height = context && context.__chuzzCanvasHeight != null
        ? Number(context.__chuzzCanvasHeight) : canvasDimension(canvas, 'height', 150);
      return [width, height];
    }
    function installCanvasContext(context) {
      if (!context || context.__chuzzGpuWrapped) { return context; }
      var canvas = context.canvas;
      var handle = context.__chuzzCanvasHandle != null ? context.__chuzzCanvasHandle : canvas && canvas.__chuzzCanvasHandle;
      if (handle == null) { return context; }
      context.__chuzzGpuWrapped = true; context.__chuzzCanvasHandle = Number(handle);
      if (canvas) { canvas.__chuzzWebGpuContext = context; }
      if (typeof gpuContextsByCanvas !== 'undefined') { gpuContextsByCanvas.set(Number(handle), context); }
      var configuredWidth, configuredHeight;
      context.configure = function (configuration) {
        configuration = configuration || {};
        var device = configuration.device;
        if (!device || !device.__gpuHandle) { throw new TypeError('GPUCanvasConfiguration.device is required'); }
        var dimensions = canvasBufferSize(canvas, context), width = dimensions[0], height = dimensions[1];
        if (!Number.isFinite(width) || !Number.isFinite(height) || width < 0 || height < 0) { throw new TypeError('invalid canvas drawing buffer size'); }
        if (context.__chuzzDevice && context.__chuzzDevice !== device) { context.unconfigure(); }
        context.__chuzzCurrentTexture = null;
        configuredWidth = width; configuredHeight = height;
        context.__chuzzDevice = device; context.__chuzzGeneration = (context.__chuzzGeneration || 0) + 1;
        context.__chuzzConfiguration = { device: device, format: configuration.format || gpu.getPreferredCanvasFormat(), usage: configuration.usage == null ? GPUTextureUsage.RENDER_ATTACHMENT : configuration.usage, alphaMode: configuration.alphaMode || 'premultiplied', viewFormats: configuration.viewFormats || [] };
        gpuCommand(device.__gpuHandle, 'configure', context.__chuzzCanvasHandle, { generation: context.__chuzzGeneration, format: context.__chuzzConfiguration.format, usage: context.__chuzzConfiguration.usage, alphaMode: context.__chuzzConfiguration.alphaMode, viewFormats: context.__chuzzConfiguration.viewFormats, width: width, height: height }, true);
        gpuCommand(device.__gpuHandle, 'setCanvasId', context.__chuzzCanvasHandle, 'canvas:#' + String(canvas.id || context.__chuzzCanvasHandle), true);
        if (gpuCanvasContexts.indexOf(context) < 0) { gpuCanvasContexts.push(context); }
      };
      context.unconfigure = function () {
        if (!context.__chuzzDevice) { return; }
        gpuCommand(context.__chuzzDevice.__gpuHandle, 'unconfigure', context.__chuzzCanvasHandle, context.__chuzzGeneration + 1, true);
        context.__chuzzDevice = null; context.__chuzzConfiguration = null; context.__chuzzCurrentTexture = null;
      };
      context.__chuzzSyncSize = function (dimensions) {
        if (!context.__chuzzConfiguration) { return; }
        dimensions = dimensions || canvasBufferSize(canvas, context);
        if (dimensions[0] !== configuredWidth || dimensions[1] !== configuredHeight) {
          context.configure(context.__chuzzConfiguration);
        }
      };
      context.getConfiguration = function () { return context.__chuzzConfiguration || null; };
      var currentWidth, currentHeight;
      context.getCurrentTexture = function () {
        var device = context.__chuzzDevice, config = context.__chuzzConfiguration;
        if (!device || !config) { throw new TypeError('GPUCanvasContext is not configured'); }
        var dimensions = canvasBufferSize(canvas, context), width = dimensions[0], height = dimensions[1];
        if (!Number.isFinite(width) || !Number.isFinite(height) || width < 0 || height < 0) { throw new TypeError('invalid canvas drawing buffer size'); }
        context.__chuzzSyncSize(dimensions);
        var args = { canvas: context.__chuzzCanvasHandle, generation: context.__chuzzGeneration, width: width, height: height };
        var current = context.__chuzzCurrentTexture;
        if (current && width === currentWidth && height === currentHeight) {
          args.reuse = true;
          gpuCommand(device.__gpuHandle, 'currentTexture', current.__gpuHandle, args, true);
          return current;
        }
        var textureId = gpuHandles++;
        var texture = gpuObject('GPUTexture', device.__gpuHandle, textureId, {}); texture.width = width; texture.height = height; texture.format = config.format; texture.usage = config.usage;
        texture.createView = function (descriptor) { var viewId = gpuHandles++; gpuCommand(device.__gpuHandle, 'createView', viewId, { texture: textureId, descriptor: viewDescriptor(descriptor) }, true); return gpuObject('GPUTextureView', device.__gpuHandle, viewId, {}); };
        texture.destroy = function () {};
        gpuCommand(device.__gpuHandle, 'currentTexture', textureId, args, true);
        context.__chuzzCurrentTexture = texture;
        currentWidth = width; currentHeight = height;
        return texture;
      };
      return context;
    }
    function patchCanvasGetContext() {
      if (typeof Object.getPrototypeOf !== "function") { return; }
      var canvas = g.document && g.document.createElement && g.document.createElement('canvas');
      var prototype = canvas && Object.getPrototypeOf(canvas);
      if (!prototype || typeof prototype.getContext !== 'function' || prototype.__chuzzGpuPatched || prototype.getContext.__chuzzCanvasLazy) { return; }
      var original = prototype.getContext;
      prototype.getContext = function (kind) { var context = original.apply(this, arguments); return String(kind).toLowerCase() === 'webgpu' ? installCanvasContext(context) : context; };
      prototype.__chuzzGpuPatched = true;
    }
    function safeCanvasInteger(value) {
      return Number.isFinite(value) && Math.floor(value) === value && Math.abs(value) <= 9007199254740991;
    }
    var native2dContexts = new Map(), gpuContextsByCanvas = new Map(), nextCanvasSource = 1;
    function canvasRequest(request, inputs) {
      if (typeof __chuzzCanvas2D !== 'function') { throw new TypeError('native 2D canvas bridge is unavailable'); }
      return __chuzzCanvas2D(request, inputs || []);
    }
    function canvasDimensions(canvas) {
      var dimensions = canvasBufferSize(canvas), width = dimensions[0], height = dimensions[1];
      if (!safeCanvasInteger(width) || !safeCanvasInteger(height) || width <= 0 || height <= 0) { throw new TypeError('invalid canvas dimensions'); }
      return [width, height];
    }
    function canvasDrawState(context) {
      return {
        matrix: [1, 0, 0, 1, 0, 0], alpha: 1, composite: 'source-over', width: 1,
        cap: 'butt', join: 'miter', miter: 10, dash: [], dashOffset: 0,
        font: '10px sans-serif', kerning: 'auto', fontStretch: 'normal', fontVariantCaps: 'normal',
        letterSpacing: 0, wordSpacing: 0, textRendering: 'auto', align: 'start', baseline: 'alphabetic',
        direction: 'inherit', smoothing: context.imageSmoothingEnabled !== false, shadowBlur: 0,
        shadowColor: 'rgba(0, 0, 0, 0)', shadowOffsetX: 0, shadowOffsetY: 0, filter: []
      };
    }
    function sourceImageFor2d(source) {
      if (!source) { throw new TypeError('drawImage source is required'); }
      var imageSource = source.__gpuImageSource;
      if (imageSource && imageSource.kind === 'bitmap') {
        return { width: Number(source.width), height: Number(source.height), image: { bitmap: imageSource.handle }, inputs: [] };
      }
      var textureSource = source.__gpuKind === 'GPUTexture' ? {
        kind: 'texture', device: source.__gpuDevice, texture: source.__gpuHandle, premultipliedAlpha: false
      } : null;
      var canvas = source.canvas || source;
      var canvasHandle = canvas && canvas.__chuzzCanvasHandle;
      var gpuContext = canvas && canvas.__chuzzWebGpuContext || gpuContextsByCanvas.get(Number(canvasHandle));
      if (!textureSource && gpuContext && gpuContext.__chuzzConfiguration) {
        var dimensions = canvasDimensions(canvas);
        textureSource = {
          kind: 'canvas', canvas: Number(canvasHandle), generation: gpuContext.__chuzzGeneration,
          width: dimensions[0], height: dimensions[1]
        };
      }
      if (textureSource) {
        var marker = Math.pow(2, 51) + nextCanvasSource++;
        var resolved = canvasRequest({ action: 'source', id: marker, serial: marker, source: textureSource }, []);
        if (!Array.isArray(resolved) || resolved.length !== 2) { throw new TypeError('native canvas source returned invalid dimensions'); }
        var width = Number(resolved[0]), height = Number(resolved[1]);
        return { width: width, height: height, marker: marker, image: { native: marker }, inputs: [] };
      }
      var twoD = canvas && (canvas.__chuzz2dContext || native2dContexts.get(Number(canvasHandle)));
      if (twoD) {
        var size = canvasDimensions(canvas);
        return { width: size[0], height: size[1], image: { canvas: Number(canvasHandle) }, inputs: [] };
      }
      if (source.__chuzzNativeImageHandle != null) {
        var imageWidth = Number(source.width), imageHeight = Number(source.height);
        return { width: imageWidth, height: imageHeight, image: { native: Number(source.__chuzzNativeImageHandle) }, inputs: [] };
      }
      throw new TypeError('drawImage source cannot be resolved by the native canvas bridge');
    }
    function native2dContext(canvas) {
      var handle = Number(canvas.__chuzzCanvasHandle);
      if (!safeCanvasInteger(handle) || handle <= 0) { throw new TypeError('canvas has no native handle'); }
      var context = {
        canvas: canvas,
        imageSmoothingEnabled: true,
        drawImage: function (source) {
          if (arguments.length !== 3 && arguments.length !== 5 && arguments.length !== 9) { throw new TypeError('drawImage expects 3, 5, or 9 arguments'); }
          var image = sourceImageFor2d(source);
          var dimensions = canvasDimensions(canvas), width = image.width, height = image.height;
          if (!safeCanvasInteger(width) || !safeCanvasInteger(height) || width <= 0 || height <= 0 || !safeCanvasInteger(width * height * 4)) { throw new TypeError('invalid drawImage source dimensions'); }
          var values;
          if (arguments.length === 3) {
            values = [0, 0, width, height, Number(arguments[1]), Number(arguments[2]), width, height];
          } else if (arguments.length === 5) {
            values = [0, 0, width, height, Number(arguments[1]), Number(arguments[2]), Number(arguments[3]), Number(arguments[4])];
          } else if (arguments.length === 9) {
            values = Array.prototype.slice.call(arguments, 1).map(Number);
          }
          var descriptor = {
            index: 0, width: width, height: height, offset: 0, length: width * height * 4
          };
          if (image.image.index != null) { descriptor.index = image.image.index; }
          if (image.image.bitmap != null) { descriptor.bitmap = image.image.bitmap; }
          if (image.image.native != null) { descriptor.native = image.image.native; }
          if (image.image.canvas != null) { descriptor.canvas = image.image.canvas; }
          var command = {
            op: 'drawImage', n: values, state: canvasDrawState(context),
            brush: { kind: 'pattern', matrix: [1, 0, 0, 1, 0, 0], repetition: 'no-repeat', image: descriptor }
          };
          try {
            canvasRequest({ action: 'submit', id: handle, width: dimensions[0], height: dimensions[1], commands: [command] }, image.inputs);
          } finally {
            if (image.marker != null) { canvasRequest({ action: 'release', id: image.marker }, []); }
          }
        },
        getImageData: function (x, y, width, height) {
          var dimensions = canvasDimensions(canvas);
          x = Number(x); y = Number(y); width = Number(width); height = Number(height);
          if (![x, y, width, height].every(Number.isFinite) || width === 0 || height === 0) { throw new TypeError('invalid getImageData rectangle'); }
          if (width < 0) { x += width; width = -width; }
          if (height < 0) { y += height; height = -height; }
          x = Math.trunc(x); y = Math.trunc(y); width = Math.trunc(width); height = Math.trunc(height);
          if (!safeCanvasInteger(width) || !safeCanvasInteger(height) || width <= 0 || height <= 0 || width > 4294967295 || height > 4294967295 || !safeCanvasInteger(width * height * 4)) { throw new TypeError('invalid getImageData dimensions'); }
          var data = __chuzzCopyBytes(canvasRequest({ action: 'read', id: handle, width: dimensions[0], height: dimensions[1], n: [x, y, width, height] }, []));
          return { data: data, width: width, height: height, colorSpace: 'srgb' };
        }
      };
      canvas.__chuzzLegacyDrawContext = context;
      native2dContexts.set(handle, context);
      return context;
    }
    g.__chuzzCreateCanvasContext = function (canvas, kind, options) {
      kind = String(kind).toLowerCase();
      var handle = Number(canvas && canvas.__chuzzCanvasHandle);
      if (!canvas || !safeCanvasInteger(handle) || handle <= 0) { return null; }
      if (kind === 'webgpu') {
        if (!canvas.__chuzzWebGpuContext) {
          canvas.__chuzzWebGpuContext = installCanvasContext({ canvas: canvas, __chuzzCanvasHandle: handle });
          gpuContextsByCanvas.set(handle, canvas.__chuzzWebGpuContext);
        }
        return canvas.__chuzzWebGpuContext;
      }
      if (kind === '2d') { return canvas.__chuzz2dContext || native2dContext(canvas); }
      return null;
    };
    var nativeCanvasContextFactory = g.__chuzzCreateCanvasContext;
    var canvas2dBridge = g.__chuzzCanvas2DBridge = {
      request: canvasRequest,
      externalSource: function () { return null; },
      copyBytes: function (value) { return new Uint8Array(__chuzzCopyBytes(value)); },
      copyBytesForInput: function (value) { return new Uint8Array(__chuzzCopyBytes(value)); },
      drawImage: function (context, source, args) {
        var legacy = context.canvas.__chuzzLegacyDrawContext;
        if (!legacy) {
          legacy = native2dContext(context.canvas);
          context.canvas.__chuzzLegacyDrawContext = legacy;
        }
        legacy.imageSmoothingEnabled = context.imageSmoothingEnabled;
        legacy.drawImage.apply(legacy, [source].concat(Array.prototype.slice.call(args, 1)));
        var size = canvasBufferSize(context.canvas), id = Number(context.canvas.__chuzzCanvasHandle);
        canvasRequest({action:'paint', id:id, width:size[0], height:size[1]}, []);
      },
      createOther: function (canvas, kind, options) { return nativeCanvasContextFactory(canvas, kind, options); }
    };
    var gpu = {
      getPreferredCanvasFormat: function () { return 'rgba8unorm'; },
      requestAdapter: function (options) { return gpuSend({ webgpu: 'requestAdapter', options: options || {} }).then(function (reply) {
        if (!reply || reply.handle == null) { return null; }
        var adapter = gpuObject('GPUAdapter', 0, reply.handle, {}); adapter.features = features(reply.features || []); adapter.limits = reply.limits || {}; adapter.info = reply.info || {};
        adapter.requestDevice = function (deviceOptions) { return createDevice(adapter, deviceOptions); }; return adapter;
      }); }
    };
    var gpuImageHandles = 1;
    g.createImageBitmap = function (source, sx, sy, sw, sh, bitmapOptions) {
      var crop = null, options = bitmapOptions || {};
      if (arguments.length >= 5 && typeof sx === 'number') {
        crop = [sx, sy, sw, sh];
      } else if (sx && typeof sx === 'object') {
        options = sx;
      }
      var descriptor = {
        source: null,
        crop: crop,
        flipY: options.imageOrientation === 'flipY',
        resizeWidth: options.resizeWidth == null ? null : Number(options.resizeWidth),
        resizeHeight: options.resizeHeight == null ? null : Number(options.resizeHeight),
        resizeQuality: options.resizeQuality || 'low',
        readPixels: false
      };
      var bytes, upload;
      if (source && source._bytes != null) {
        bytes = __chuzzCopyBytes(source._bytes);
        upload = gpuUpload(bytes, 0, bytes.length);
        descriptor.source = { kind: 'encoded', data: upload };
      } else if (source && source.data != null && source.width != null && source.height != null) {
        bytes = __chuzzCopyBytes(source.data);
        upload = gpuUpload(bytes, 0, bytes.length);
        descriptor.source = { kind: 'pixels', width: Number(source.width), height: Number(source.height), data: upload };
      } else {
        return Promise.reject(new TypeError('createImageBitmap source is not supported by the native image bridge'));
      }
      var id = gpuImageHandles++;
      return gpuSend({ webgpu: 'command', device: 0, command: { op: 'createImageBitmap', handle: id, args: descriptor } }, false, [upload]).then(function (reply) {
        if (!reply || reply.handle !== id || !Number.isFinite(reply.width) || !Number.isFinite(reply.height)) { throw new TypeError('invalid native ImageBitmap reply'); }
        var bitmap = {
          width: reply.width,
          height: reply.height,
          __gpuImageSource: { kind: 'bitmap', handle: id },
          close: function () {
            if (!bitmap.__gpuImageSource) { return; }
            gpuSend({ webgpu: 'command', device: 0, command: { op: 'closeImage', handle: id, args: {} } }, true);
            bitmap.__gpuImageSource = null;
          }
        };
        return bitmap;
      });
    };
    g.navigator.gpu = gpu;
    patchCanvasGetContext();
    g.GPUBufferUsage = g.GPUBufferUsage || { MAP_READ:1, MAP_WRITE:2, COPY_SRC:4, COPY_DST:8, INDEX:16, VERTEX:32, UNIFORM:64, STORAGE:128, INDIRECT:256, QUERY_RESOLVE:512 };
    g.GPUTextureUsage = g.GPUTextureUsage || { COPY_SRC:1, COPY_DST:2, TEXTURE_BINDING:4, STORAGE_BINDING:8, RENDER_ATTACHMENT:16 };
    g.GPUShaderStage = g.GPUShaderStage || { VERTEX:1, FRAGMENT:2, COMPUTE:4 };
    g.GPUMapMode = g.GPUMapMode || { READ:1, WRITE:2 };
    g.GPUColorWrite = g.GPUColorWrite || { RED:1, GREEN:2, BLUE:4, ALPHA:8, ALL:15 };
    g.GPUTextureAspect = g.GPUTextureAspect || { ALL:'all', STENCIL_ONLY:'stencil-only', DEPTH_ONLY:'depth-only' };
  }
})(globalThis);"#,
    ),
];

const LAZY_STUBS: &str = r#"(function (g) {
  'use strict';
  var run = g.eval;
  function installLazy(names, entries) {
    var loaded = false;
    function load() {
      if (loaded) return;
      loaded = true;
      for (var i = 0; i < entries.length; i++) {
        var e = entries[i];
        if (e[0]) { try { delete e[0][e[1]]; } catch (_) {} }
      }
      for (var n = 0; n < names.length; n++) {
        var src = __chuzzBootstrapSource(names[n]);
        if (src) run(src);
      }
    }
    for (var i = 0; i < entries.length; i++) {
      (function (obj, prop) {
        if (!obj || (prop in obj)) return;
        Object.defineProperty(obj, prop, {
          configurable: true,
          enumerable: prop.indexOf('__chuzz') !== 0,
          get: function () { load(); return obj[prop]; },
          set: function (v) {
            Object.defineProperty(obj, prop, { configurable: true, enumerable: prop.indexOf('__chuzz') !== 0, writable: true, value: v });
          }
        });
      })(entries[i][0], entries[i][1]);
    }
    return load;
  }
  function installLazyCtor(names, prop, entries) {
    var load = installLazy(names, entries || []);
    if (prop in g) return load;
    var stub = function () {
      load();
      var C = g[prop];
      if (!C || C === stub) throw new TypeError(prop + ' is unavailable');
      if (new.target) return Reflect.construct(C, arguments, new.target);
      return C.apply(this, arguments);
    };
    g[prop] = stub;
    return load;
  }
  if (typeof __chuzzWsConnect === 'function' && typeof __chuzzWsSubscribe === 'function') {
    installLazyCtor(['websocket'], 'WebSocket', [[g, 'WebSocket']]);
  }
  if (typeof __chuzzMediaControl === 'function') {
    var loadMedia = installLazy(['media'], [[g.navigator, 'mediaDevices']]);
    ['MediaStream', 'MediaStreamTrack'].forEach(function (name) {
      if (name in g) return;
      var stub = function () {
        loadMedia();
        var C = g[name];
        if (!C || C === stub) throw new TypeError(name + ' is unavailable');
        if (new.target) return Reflect.construct(C, arguments, new.target);
        return C.apply(this, arguments);
      };
      g[name] = stub;
    });
  }
  if (typeof __chuzzGpuSend === 'function' && typeof __chuzzGpuSubscribe === 'function') {
    g.GPUBufferUsage = g.GPUBufferUsage || { MAP_READ:1, MAP_WRITE:2, COPY_SRC:4, COPY_DST:8, INDEX:16, VERTEX:32, UNIFORM:64, STORAGE:128, INDIRECT:256, QUERY_RESOLVE:512 };
    g.GPUTextureUsage = g.GPUTextureUsage || { COPY_SRC:1, COPY_DST:2, TEXTURE_BINDING:4, STORAGE_BINDING:8, RENDER_ATTACHMENT:16 };
    g.GPUShaderStage = g.GPUShaderStage || { VERTEX:1, FRAGMENT:2, COMPUTE:4 };
    g.GPUMapMode = g.GPUMapMode || { READ:1, WRITE:2 };
    g.GPUColorWrite = g.GPUColorWrite || { RED:1, GREEN:2, BLUE:4, ALPHA:8, ALL:15 };
    g.GPUTextureAspect = g.GPUTextureAspect || { ALL:'all', STENCIL_ONLY:'stencil-only', DEPTH_ONLY:'depth-only' };
    var loadGpu = installLazy(['webgpu', 'canvas2d'], [
      [g.navigator, 'gpu'],
      [g, '__chuzzCanvas2DBridge']
    ]);
    ['createImageBitmap', 'GPUError', 'GPUValidationError', 'GPUOutOfMemoryError', 'GPUInternalError'].forEach(function (name) {
      if (name in g) return;
      var stub = function () {
        loadGpu();
        var C = g[name];
        if (!C || C === stub) throw new TypeError(name + ' is unavailable');
        if (new.target) return Reflect.construct(C, arguments, new.target);
        return C.apply(this, arguments);
      };
      g[name] = stub;
    });
    g.__chuzzEnsureWebGpu = loadGpu;
    var createCtxStub = function (canvas, kind, options) {
      loadGpu();
      if (g.__chuzzCreateCanvasContext === createCtxStub) return null;
      return g.__chuzzCreateCanvasContext(canvas, kind, options);
    };
    g.__chuzzCreateCanvasContext = createCtxStub;
    g.__chuzzCanvasResize = function () {};
    var dataUrlStub = function (canvas, type) {
      loadGpu();
      if (g.__chuzzCanvasDataURL === dataUrlStub) throw new TypeError('native canvas export is unavailable');
      return g.__chuzzCanvasDataURL(canvas, type);
    };
    g.__chuzzCanvasDataURL = dataUrlStub;
  }
})(globalThis);"#;

pub(crate) fn lazy_source(name: &str) -> Option<&'static str> {
    if name == "canvas2d" {
        return Some(canvas2d::SOURCE);
    }
    LAZY_BOOTSTRAPS
        .iter()
        .find(|(entry, _)| *entry == name)
        .map(|(_, source)| *source)
}

fn eager_source() -> Arc<PageSource> {
    static SOURCE_CACHE: OnceLock<Arc<PageSource>> = OnceLock::new();
    Arc::clone(SOURCE_CACHE.get_or_init(|| {
        let env_src = LAZY_BOOTSTRAPS
            .iter()
            .find(|(entry, _)| *entry == "environment")
            .map(|(_, source)| *source)
            .expect("environment bootstrap");
        Arc::new(PageSource {
            text: Arc::from(format!("{env_src}\n{LAZY_STUBS}")),
            url: Arc::from("chuzz:page-bootstrap/environment"),
        })
    }))
}

/// Install the eager environment + network bootstraps and lazy stubs for heavy subsystems.
pub fn install(document: &mut EkojitDocument) -> Result<(), String> {
    document
        .eval_source(eager_source())
        .map(|_| ())
        .map_err(|error| format!("could not install Ekojit bootstrap: {error}"))?;
    crate::page_ekojit_network::install(document)?;
    Ok(())
}
