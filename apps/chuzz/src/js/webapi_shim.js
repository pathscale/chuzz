(function (g) {
  'use strict';
  function call(op) { return __chuzzPlatformCall(JSON.stringify(op)); }
  function fail(name, message) { var error = new Error(message); error.name = name; throw error; }

  var PortEnvelope = '__chuzzPortTransfer';
  var ports = Object.create(null);

  function addListener(target, type, callback) {
    if (typeof callback !== 'function' && !(callback && typeof callback.handleEvent === 'function')) return;
    var key = String(type);
    var list = target._listeners[key] || (target._listeners[key] = []);
    if (list.indexOf(callback) < 0) list.push(callback);
  }

  function removeListener(target, type, callback) {
    var list = target._listeners[String(type)];
    if (!list) return;
    var index = list.indexOf(callback);
    if (index >= 0) list.splice(index, 1);
  }

  function fireTargetEvent(target, event) {
    var type = String(event.type || '');
    var called = [];
    var invoke = function (fn) {
      if (!fn || called.indexOf(fn) >= 0) return;
      called.push(fn);
      if (typeof fn === 'function') fn.call(target, event);
      else if (typeof fn.handleEvent === 'function') fn.handleEvent(event);
    };
    var prop = target['on' + type];
    if (typeof prop === 'function') invoke(prop);
    var list = (target._listeners && target._listeners[type] || []).slice();
    for (var i = 0; i < list.length; i++) invoke(list[i]);
    var nativeList = (target.__listeners || []).slice();
    for (var n = 0; n < nativeList.length; n++) {
      var record = nativeList[n];
      if (record && String(record.type) === type) invoke(record.callback);
    }
  }

  // Structured clone wire (v2)
  var cloneViewTypes = {
    Uint8Array: g.Uint8Array, Uint8ClampedArray: g.Uint8ClampedArray, Int8Array: g.Int8Array,
    Uint16Array: g.Uint16Array, Int16Array: g.Int16Array, Uint32Array: g.Uint32Array,
    Int32Array: g.Int32Array, Float32Array: g.Float32Array, Float64Array: g.Float64Array,
    DataView: g.DataView
  };
  function encode(root) {
    if (root === null) return '{"v":2,"top":{"t":"null"},"nodes":[]}';
    var rootTy = typeof root;
    if (rootTy === 'undefined') return '{"v":2,"top":{"t":"undef"},"nodes":[]}';
    if (rootTy === 'boolean') return root ? '{"v":2,"top":{"t":"boolean","v":true},"nodes":[]}' : '{"v":2,"top":{"t":"boolean","v":false},"nodes":[]}';
    if (rootTy === 'string') return '{"v":2,"top":{"t":"string","v":' + JSON.stringify(root) + '},"nodes":[]}';
    if (rootTy === 'number') return '{"v":2,"top":{"t":"num","v":' + JSON.stringify(String(root)) + '},"nodes":[]}';
    if (rootTy !== 'object') fail('DataCloneError', 'Value cannot be cloned');
    var seenMap = typeof Map === 'function' ? new Map() : null;
    var seen = seenMap ? null : [];
    var seenCount = 0;
    var nodes = [];
    function walk(v, depth) {
      if (depth > 64) fail('DataCloneError', 'Structured clone depth exceeded');
      if (v === null) return { t: 'null' };
      var ty = typeof v;
      if (ty === 'undefined') return { t: 'undef' };
      if (ty === 'boolean' || ty === 'string') return { t: ty, v: v };
      if (ty === 'number') return { t: 'num', v: String(v) };
      if (ty !== 'object') fail('DataCloneError', 'Value cannot be cloned');
      var existing = seenMap ? seenMap.get(v) : seen.indexOf(v);
      if (existing !== undefined && existing !== -1) return { t: 'ref', i: existing };
      var index = seenCount++;
      if (seenMap) seenMap.set(v, index); else seen.push(v);
      if (Array.isArray(v)) {
        var len = v.length, items = new Array(len);
        for (var k = 0; k < len; k++) items[k] = walk(v[k], depth + 1);
        nodes[index] = { t: 'array', len: len, items: items };
        return { t: 'ref', i: index };
      }
      var tag = Object.prototype.toString.call(v);
      if (tag === '[object ArrayBuffer]') {
        var u = new Uint8Array(v), uLen = u.length, bytes = new Array(uLen);
        for (var j = 0; j < uLen; j++) bytes[j] = u[j];
        nodes[index] = { t: 'buffer', bytes: bytes };
        return { t: 'ref', i: index };
      }
      if (tag.slice(0, 8) === '[object ' && tag.slice(-6) === 'Array]') {
        nodes[index] = { t: 'view', name: tag.slice(8, -1), buf: walk(v.buffer, depth + 1), off: v.byteOffset, len: v.byteLength };
        return { t: 'ref', i: index };
      }
      if (tag === '[object DataView]') {
        nodes[index] = { t: 'view', name: 'DataView', buf: walk(v.buffer, depth + 1), off: v.byteOffset, len: v.byteLength };
        return { t: 'ref', i: index };
      }
      if (tag !== '[object Object]') fail('DataCloneError', 'Unsupported structured clone object: ' + tag);
      var keys = Object.keys(v), props = new Array(keys.length);
      for (var p = 0; p < keys.length; p++) props[p] = [keys[p], walk(v[keys[p]], depth + 1)];
      nodes[index] = { t: 'object', props: props };
      return { t: 'ref', i: index };
    }
    var top = walk(root, 0);
    return JSON.stringify({ v: 2, top: top, nodes: nodes });
  }

  function decode(wire) {
    var graph = JSON.parse(wire);
    if (!graph || graph.v !== 2 || !Array.isArray(graph.nodes)) fail('DataCloneError', 'Invalid structured clone graph');
    var graphNodes = graph.nodes, nodeCount = graphNodes.length;
    var values = nodeCount ? new Array(nodeCount) : null;
    function read(ref) {
      if (!ref || typeof ref !== 'object') fail('DataCloneError', 'Invalid clone reference');
      if (ref.t === 'ref') return values[ref.i];
      if (ref.t === 'null') return null;
      if (ref.t === 'undef') return undefined;
      if (ref.t === 'boolean' || ref.t === 'string') return ref.v;
      if (ref.t === 'num') return Number(ref.v);
      fail('DataCloneError', 'Invalid clone primitive');
    }
    if (!nodeCount) return read(graph.top);
    var hasView = false, hasContainer = false, i, node;
    for (i = 0; i < nodeCount; i++) {
      node = graphNodes[i];
      if (!node || typeof node !== 'object') fail('DataCloneError', 'Invalid clone node');
      if (node.t === 'array') { values[i] = new Array(node.len); hasContainer = true; }
      else if (node.t === 'object') { values[i] = {}; hasContainer = true; }
      else if (node.t === 'buffer') {
        var b = new ArrayBuffer(node.bytes.length);
        var u = new Uint8Array(b);
        for (var j = 0; j < node.bytes.length; j++) u[j] = node.bytes[j];
        values[i] = b;
      } else if (node.t === 'view') { hasView = true; }
      else fail('DataCloneError', 'Unknown clone node');
    }
    if (hasContainer) {
      for (i = 0; i < nodeCount; i++) {
        node = graphNodes[i];
        if (node.t === 'array') {
          for (var k = 0; k < node.items.length; k++) values[i][k] = read(node.items[k]);
        } else if (node.t === 'object') {
          for (var p = 0; p < node.props.length; p++) values[i][node.props[p][0]] = read(node.props[p][1]);
        }
      }
    }
    if (hasView) {
      for (i = 0; i < nodeCount; i++) {
        node = graphNodes[i];
        if (node.t !== 'view') continue;
        var C = cloneViewTypes[node.name];
        if (!C) fail('DataCloneError', 'Unsupported typed view: ' + node.name);
        var buffer = read(node.buf);
        if (Object.prototype.toString.call(buffer) !== '[object ArrayBuffer]') fail('DataCloneError', 'Invalid typed view buffer');
        if (node.name === 'DataView') values[i] = new DataView(buffer, node.off, node.len);
        else values[i] = new C(buffer, node.off, node.len / C.BYTES_PER_ELEMENT);
      }
    }
    return read(graph.top);
  }

  // Frames
  var frameInfo = null;
  try { frameInfo = call({ op: 'frame-info' }); } catch (_) { frameInfo = null; }
  var frameProxies = Object.create(null);
  function frameChildren(context) {
    try { return call({ op: 'frame-children', context: context }) || []; } catch (_) { return []; }
  }
  function postToFrame(context, message, options, transfer) {
    var targetOrigin;
    if (Array.isArray(options)) {
      transfer = options;
      targetOrigin = '/';
    } else {
      targetOrigin = options;
      if (options !== null && typeof options === 'object') {
        targetOrigin = options.targetOrigin;
        transfer = options.transfer;
      }
      targetOrigin = targetOrigin === undefined ? '/' : String(targetOrigin);
    }
    var moved = [];
    if (transfer != null) {
      if (typeof transfer !== 'object' || typeof transfer.length !== 'number') fail('TypeError', 'Transfer list must be a sequence');
      for (var i = 0; i < transfer.length; i++) {
        var port = transfer[i];
        if (!(port instanceof MessagePort) || port._closed) fail('DataCloneError', 'Only open MessagePorts can be transferred');
        if (moved.indexOf(port) !== -1) fail('DataCloneError', 'A port appears twice in the transfer list');
        moved.push(port);
      }
    }
    var wire = encode(message);
    call({ op: 'frame-post', target: context, wire: wire, targetOrigin: targetOrigin, ports: moved.map(function (port) { return port._id; }) });
    moved.forEach(function (port) { port._closed = true; delete ports[port._id]; });
  }
  function frameParentOf(context) {
    if (context === frameInfo.self) return frameInfo.parent;
    return frameInfo.top;
  }
  function windowFor(context) {
    if (context === null || context === undefined || !frameInfo) return null;
    if (context === frameInfo.self) return g;
    var proxy = frameProxies[context];
    if (proxy) return proxy;
    var base = {};
    var self = function () { return proxy; };
    Object.defineProperties(base, {
      postMessage: { value: function postMessage(message, options, transfer) { postToFrame(context, message, options, transfer); } },
      window: { get: self }, self: { get: self }, frames: { get: self },
      parent: { get: function () { var p = frameParentOf(context); return p === null || p === undefined ? proxy : windowFor(p); } },
      top: { get: function () { return windowFor(frameInfo.top); } },
      closed: { value: false },
      length: { get: function () { return frameChildren(context).length; } },
      opener: { value: null },
      focus: { value: function focus() {} }, blur: { value: function blur() {} }, close: { value: function close() {} },
      addEventListener: { value: function addEventListener() {} },
      removeEventListener: { value: function removeEventListener() {} },
      dispatchEvent: { value: function dispatchEvent() { return true; } }
    });
    proxy = typeof Proxy === 'function' ? new Proxy(base, { get: function (target, key) {
      if (typeof key === 'number') key = String(key);
      if (typeof key !== 'string' || key in target) return target[key];
      var children = frameChildren(context);
      if (/^(?:0|[1-9][0-9]*)$/.test(key)) { var child = children[Number(key)]; return child ? windowFor(child.context) : undefined; }
      for (var i = 0; i < children.length; i++) if (children[i].name === key) return windowFor(children[i].context);
      if (key in g) return g[key];
      return undefined;
    } }) : base;
    frameProxies[context] = proxy;
    return proxy;
  }

  function framesView(context) {
    var base = {};
    return typeof Proxy === 'function' ? new Proxy(base, { get: function (target, key) {
      if (typeof key === 'number') key = String(key);
      if (typeof key === 'string') {
        if (key in target) return target[key];
        var children = frameChildren(context);
        if (key === 'length') return children.length;
        if (/^(?:0|[1-9][0-9]*)$/.test(key)) { var child = children[Number(key)]; return child ? windowFor(child.context) : undefined; }
        for (var i = 0; i < children.length; i++) if (children[i].name === key) return windowFor(children[i].context);
      }
      return g[key];
    } }) : base;
  }
  var ownFrames = frameInfo ? framesView(frameInfo.self) : null;
  if (frameInfo) {
    g.__chuzzIframeContentWindow = function (node) {
      try {
        if (!frameInfo || node === null || node === undefined) return null;
        var context = Number(call({ op: 'frame-child', node: Number(node), name: '' }));
        if (!isFinite(context)) return null;
        return windowFor(context);
      } catch (_) { return null; }
    };
  }

  // MessagePorts and MessageChannel
  function MessagePort(id) {
    if (!(this instanceof MessagePort)) fail('TypeError', "Failed to construct 'MessagePort': use new");
    this._id = id;
    this._closed = false;
    this._started = false;
    this._listeners = Object.create(null);
    this._onmessage = null;
    var port = this;
    Object.defineProperty(this, 'onmessage', {
      configurable: true,
      enumerable: true,
      get: function () { return port._onmessage || null; },
      set: function (callback) {
        port._onmessage = typeof callback === 'function' ? callback : null;
        if (port._onmessage && !port._closed) port.start();
      }
    });
    this.addEventListener = function (type, callback) { addListener(port, type, callback); };
    this.removeEventListener = function (type, callback) { removeListener(port, type, callback); };
    ports[id] = this;
  }
  if (typeof EventTarget === 'function') {
    var portProto = Object.create(EventTarget.prototype);
    portProto.constructor = MessagePort;
    MessagePort.prototype = portProto;
  }
  MessagePort.prototype.postMessage = function (message, transfer) {
    if (this._closed) fail('InvalidStateError', 'MessagePort is closed');
    if (transfer !== null && typeof transfer === 'object' && !Array.isArray(transfer)) transfer = transfer.transfer;
    var moved = [];
    if (transfer != null) {
      if (typeof transfer !== 'object' || typeof transfer.length !== 'number') fail('TypeError', 'Transfer list must be a sequence');
      for (var i = 0; i < transfer.length; i++) {
        var port = transfer[i];
        if (!(port instanceof MessagePort) || port._closed) fail('DataCloneError', 'Only open MessagePorts can be transferred');
        if (port === this) fail('DataCloneError', 'A port cannot transfer itself');
        if (moved.indexOf(port) !== -1) fail('DataCloneError', 'A port appears twice in the transfer list');
        moved.push(port);
      }
    }
    if (!moved.length) { call({ op: 'port-post', id: this._id, wire: encode(message) }); return; }
    var ids = moved.map(function (port) { return port._id; });
    var envelope = {}; envelope[PortEnvelope] = ids; envelope.data = message;
    var wire = encode(envelope);
    call({ op: 'port-release', ports: ids });
    try { call({ op: 'port-post', id: this._id, wire: wire }); }
    catch (error) { call({ op: 'port-adopt', ports: ids }); throw error; }
    moved.forEach(function (port) { port._closed = true; delete ports[port._id]; });
  };
  function dispatchPortEvent(port, data) {
    var received = [];
    if (data && typeof data === 'object' && Array.isArray(data[PortEnvelope])) {
      var ids = data[PortEnvelope].filter(function (id) { return typeof id === 'number'; });
      call({ op: 'port-adopt', ports: ids });
      data = data.data;
      received = ids.map(function (id) { return ports[id] || new MessagePort(id); });
    }
    var event = new Event('message');
    Object.defineProperty(event, 'data', { value: data, configurable: true, enumerable: true, writable: true });
    Object.defineProperty(event, 'origin', { value: '', configurable: true, enumerable: true });
    Object.defineProperty(event, 'ports', { value: received, configurable: true, enumerable: true });
    try { fireTargetEvent(port, event); } catch (error) {
      if (g.console && typeof g.console.error === 'function') { try { g.console.error('port message dispatch failed: ' + String(error && error.stack || error)); } catch (_) {} }
    }
  }
  MessagePort.prototype.start = function () {
    if (this._closed) fail('InvalidStateError', 'MessagePort is closed');
    this._started = true;
    call({ op: 'port-start', id: this._id });
  };
  MessagePort.prototype.close = function () {
    if (this._closed) return;
    this._closed = true;
    delete ports[this._id];
    call({ op: 'port-close', id: this._id });
  };
  MessagePort.prototype.addEventListener = function (type, callback) { addListener(this, type, callback); };
  MessagePort.prototype.removeEventListener = function (type, callback) { removeListener(this, type, callback); };
  MessagePort.prototype.dispatchEvent = function (event) { fireTargetEvent(this, event); return !event.defaultPrevented; };
  function MessageChannel() {
    if (!(this instanceof MessageChannel)) fail('TypeError', "Failed to construct 'MessageChannel': use new");
    var id = Number(call({ op: 'port-pair' }));
    this.port1 = new MessagePort(id);
    this.port2 = new MessagePort(id + 1);
  }

  // Dedicated Worker proxies
  var workers = Object.create(null);
  function ChuzzWorker(url) {
    if (!(this instanceof ChuzzWorker)) fail('TypeError', "Failed to construct 'Worker': use new");
    var id = Number(__chuzzWorkerCreate(String(url)));
    this._id = id;
    this._onmessage = null;
    this._listeners = Object.create(null);
    this._closed = false;
    this._pendingWorkerItems = [];
    var selfW = this;
    Object.defineProperty(this, 'onmessage', {
      configurable: true,
      enumerable: true,
      get: function () { return selfW._onmessage || null; },
      set: function (callback) {
        selfW._onmessage = typeof callback === 'function' ? callback : null;
        if (selfW._onmessage) flushWorkerPending(selfW);
      }
    });
    this.addEventListener = function (type, callback) {
      addListener(selfW, type, callback);
      if (String(type) === 'message') flushWorkerPending(selfW);
    };
    this.removeEventListener = function (type, callback) {
      removeListener(selfW, type, callback);
    };
    workers[id] = this;
  }
  if (typeof EventTarget === 'function') {
    var chuzzWorkerProto = Object.create(EventTarget.prototype);
    chuzzWorkerProto.constructor = ChuzzWorker;
    ChuzzWorker.prototype = chuzzWorkerProto;
  }
  ChuzzWorker.prototype.postMessage = function (message, transfer) {
    if (this._closed) return;
    if (transfer !== null && typeof transfer === 'object' && !Array.isArray(transfer)) transfer = transfer.transfer;
    var moved = [];
    if (transfer != null) {
      if (typeof transfer !== 'object' || typeof transfer.length !== 'number') fail('TypeError', 'Transfer list must be a sequence');
      for (var i = 0; i < transfer.length; i++) {
        var port = transfer[i];
        if (!(port instanceof MessagePort) || port._closed) fail('DataCloneError', 'Only open MessagePorts can be transferred');
        if (moved.indexOf(port) !== -1) fail('DataCloneError', 'A port appears twice in the transfer list');
        moved.push(port);
      }
    }
    if (!moved.length) { __chuzzWorkerPost(this._id, encode(message)); return; }
    var ids = moved.map(function (port) { return port._id; });
    var envelope = {}; envelope[PortEnvelope] = ids; envelope.data = message;
    var wire = encode(envelope);
    call({ op: 'port-release', ports: ids });
    try { __chuzzWorkerPost(this._id, wire); }
    catch (error) { call({ op: 'port-adopt', ports: ids }); throw error; }
    moved.forEach(function (port) { port._closed = true; delete ports[port._id]; });
  };
  ChuzzWorker.prototype.terminate = function () {
    if (this._closed) return;
    this._closed = true;
    delete workers[this._id];
    __chuzzWorkerTerminate(this._id);
  };
  ChuzzWorker.prototype.addEventListener = function (type, callback) {
    addListener(this, type, callback);
    if (String(type) === 'message') flushWorkerPending(this);
  };
  ChuzzWorker.prototype.removeEventListener = function (type, callback) {
    removeListener(this, type, callback);
  };
  ChuzzWorker.prototype.dispatchEvent = function (event) {
    fireTargetEvent(this, event);
    return !event.defaultPrevented;
  };

  function deliverFrameMessages() {
    if (!frameInfo) return;
    var items = call({ op: 'frame-read' }) || [];
    items.forEach(function (item) {
      var type = 'message', data = null;
      try { data = decode(item.wire); } catch (_) { type = 'messageerror'; }
      var event = new Event(type);
      Object.defineProperty(event, 'data', { value: data, configurable: true, enumerable: true, writable: true });
      Object.defineProperty(event, 'origin', { value: item.origin, configurable: true, enumerable: true });
      Object.defineProperty(event, 'source', { value: windowFor(item.source), configurable: true, enumerable: true });
      Object.defineProperty(event, 'lastEventId', { value: '', configurable: true, enumerable: true });
      var received = (item.ports || []).map(function (id) { return ports[id] || new MessagePort(id); });
      Object.defineProperty(event, 'ports', { value: received, configurable: true, enumerable: true });
      try { g.dispatchEvent(event); } catch (error) {
        if (g.console && typeof g.console.error === 'function') { try { g.console.error('frame message dispatch failed: ' + String(error && error.stack || error)); } catch (_) {} }
      }
    });
  }

  function workerHasMessageHandler(worker) {
    return typeof worker._onmessage === 'function'
      || !!(worker._listeners && worker._listeners.message && worker._listeners.message.length)
      || !!(worker.__listeners && worker.__listeners.some(function (r) { return r && r.type === 'message'; }));
  }

  function deliverWorkerItem(worker, item) {
    var data; var receivedPorts = [];
    try { data = decode(item.wire); } catch (_) { return; }
    if (data && typeof data === 'object' && Array.isArray(data[PortEnvelope])) {
      var transferred = data[PortEnvelope].filter(function (id) { return typeof id === 'number'; });
      call({ op: 'port-adopt', ports: transferred });
      data = data.data;
      receivedPorts = transferred.map(function (id) { return ports[id] || new MessagePort(id); });
    }
    var event = new Event('message');
    Object.defineProperty(event, 'data', { value: data, configurable: true, enumerable: true, writable: true });
    Object.defineProperty(event, 'origin', { value: '', configurable: true, enumerable: true });
    Object.defineProperty(event, 'ports', { value: receivedPorts, configurable: true, enumerable: true });
    try {
      fireTargetEvent(worker, event);
    } catch (error) {
      if (g.console && typeof g.console.error === 'function') { try { g.console.error('worker message dispatch failed: ' + String(error && error.stack || error)); } catch (_) {} }
    }
  }

  function flushWorkerPending(worker) {
    if (!workerHasMessageHandler(worker)) return;
    var pending = worker._pendingWorkerItems;
    if (!pending || !pending.length) return;
    worker._pendingWorkerItems = [];
    for (var i = 0; i < pending.length; i++) deliverWorkerItem(worker, pending[i]);
  }

  function pump() {
    deliverFrameMessages();
    var items = call({ op: 'port-read' }) || [];
    items.forEach(function (item) {
      var port = ports[item.id];
      if (!port || port._closed) return;
      var data;
      try { data = decode(item.wire); } catch (_) { return; }
      dispatchPortEvent(port, data);
    });
    var witems = [];
    try { witems = JSON.parse(__chuzzWorkerPollAll()); } catch (_) { witems = []; }
    witems.forEach(function (item) {
      var worker = workers[item.id];
      if (!worker || worker._closed) return;
      if (!workerHasMessageHandler(worker)) {
        worker._pendingWorkerItems.push(item);
        return;
      }
      deliverWorkerItem(worker, item);
    });
  }

  // CSPRNG-only crypto.getRandomValues
  if (!g.crypto || typeof g.crypto.getRandomValues !== 'function') {
    var requireRandomBytes = function (n) {
      if (typeof __chuzzRandomBytes !== 'function') {
        fail('NotSupportedError', 'CSPRNG intrinsic is unavailable');
      }
      return __chuzzRandomBytes(n);
    };
    g.crypto = {
      getRandomValues: function (arr) {
        if (!arr || (arr.byteLength === undefined && arr.length === undefined)) {
          fail('TypeMismatchError', 'The argument must be an integer typed array');
        }
        var n = arr.byteLength !== undefined ? arr.byteLength : arr.length;
        if (n > 65536) fail('QuotaExceededError', 'The requested byte length exceeds 65536');
        var bytes = requireRandomBytes(n);
        if (arr.buffer) {
          var view = new Uint8Array(arr.buffer, arr.byteOffset || 0, n);
          for (var i = 0; i < n; i++) view[i] = bytes[i];
        } else {
          for (var j = 0; j < n; j++) arr[j] = bytes[j];
        }
        return arr;
      },
      randomUUID: function () {
        var b = requireRandomBytes(16).slice();
        b[6] = (b[6] & 15) | 64;
        b[8] = (b[8] & 63) | 128;
        var s = '';
        for (var i = 0; i < 16; i++) s += (b[i] + 256).toString(16).slice(1);
        return s.slice(0, 8) + '-' + s.slice(8, 12) + '-' + s.slice(12, 16) + '-' + s.slice(16, 20) + '-' + s.slice(20);
      }
    };
  }

  // Coherent Navigator helpers and UA Client Hints
  if (g.navigator) {
    if (typeof g.navigator.javaEnabled !== 'function') {
      g.navigator.javaEnabled = function () { return false; };
    }
    var emptyList = function () {
      var arr = [];
      arr.item = function () { return null; };
      arr.namedItem = function () { return null; };
      arr.refresh = function () {};
      return arr;
    };
    if (!g.navigator.plugins) g.navigator.plugins = emptyList();
    if (!g.navigator.mimeTypes) g.navigator.mimeTypes = emptyList();
    if (!g.navigator.userAgentData && g.navigator.__chuzzUaHints) {
      var meta = g.navigator.__chuzzUaHints;
      delete g.navigator.__chuzzUaHints;
      g.navigator.userAgentData = {
        brands: meta.brands,
        mobile: false,
        platform: meta.platform,
        toJSON: function () {
          return { brands: meta.brands, mobile: false, platform: meta.platform };
        },
        getHighEntropyValues: function (hints) {
          var out = { brands: meta.brands, mobile: false, platform: meta.platform };
          var list = Array.isArray(hints) ? hints : [];
          for (var i = 0; i < list.length; i++) {
            var h = String(list[i]);
            if (h === 'architecture') out.architecture = meta.architecture;
            else if (h === 'bitness') out.bitness = meta.bitness;
            else if (h === 'fullVersionList') out.fullVersionList = meta.fullVersionList;
            else if (h === 'model') out.model = '';
            else if (h === 'platformVersion') out.platformVersion = meta.platformVersion;
            else if (h === 'uaFullVersion') out.uaFullVersion = meta.uaFullVersion;
            else if (h === 'wow64') out.wow64 = false;
            else if (h === 'formFactors') out.formFactors = ['Desktop'];
          }
          return Promise.resolve(out);
        }
      };
    }
  }

  // Page network: XMLHttpRequest and fetch over the host network bridge
  function bytesFromB64(b64) {
    var bin = atob(b64 || '');
    var out = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }
  function b64FromBytes(bytes) {
    var s = '';
    for (var i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
    return btoa(s);
  }
  function b64FromText(text) {
    if (typeof TextEncoder === 'function') { return b64FromBytes(new TextEncoder().encode(String(text))); }
    return btoa(String(text));
  }
  function textFromB64(b64) {
    var bytes = bytesFromB64(b64);
    if (typeof TextDecoder === 'function') {
      try { return new TextDecoder('utf-8').decode(bytes); } catch (_) {}
    }
    var out = '';
    for (var i = 0; i < bytes.length; i++) out += String.fromCharCode(bytes[i]);
    return out;
  }
  function pageNetSync(request) {
    return JSON.parse(__chuzzPageNetSync(JSON.stringify(request)));
  }
  function pageResolveUrl(url) {
    var raw = String(url);
    if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw)) return raw;
    try { if (g.location && g.location.href) return new URL(raw, g.location.href).href; } catch (_) {}
    return raw;
  }
  function PageXMLHttpRequest() {
    this.readyState = 0; this.status = 0; this.statusText = ''; this.responseText = ''; this.response = '';
    this.responseType = ''; this.responseURL = ''; this.timeout = 0; this.withCredentials = false;
    this._method = 'GET'; this._url = ''; this._async = true; this._headers = []; this._respHeaders = [];
    this._listeners = Object.create(null); this._mime = ''; this._aborted = false;
    this.onreadystatechange = null; this.onloadstart = null; this.onprogress = null; this.onload = null;
    this.onerror = null; this.onloadend = null; this.onabort = null; this.ontimeout = null;
    this.upload = {
      _listeners: Object.create(null),
      addEventListener: function (type, fn) { addListener(this, type, fn); },
      removeEventListener: function (type, fn) { removeListener(this, type, fn); }
    };
  }
  PageXMLHttpRequest.UNSENT = PageXMLHttpRequest.prototype.UNSENT = 0;
  PageXMLHttpRequest.OPENED = PageXMLHttpRequest.prototype.OPENED = 1;
  PageXMLHttpRequest.HEADERS_RECEIVED = PageXMLHttpRequest.prototype.HEADERS_RECEIVED = 2;
  PageXMLHttpRequest.LOADING = PageXMLHttpRequest.prototype.LOADING = 3;
  PageXMLHttpRequest.DONE = PageXMLHttpRequest.prototype.DONE = 4;
  PageXMLHttpRequest.prototype.addEventListener = function (type, fn) { addListener(this, type, fn); };
  PageXMLHttpRequest.prototype.removeEventListener = function (type, fn) { removeListener(this, type, fn); };
  PageXMLHttpRequest.prototype._fire = function (type) {
    var event = { type: type, target: this, currentTarget: this };
    try { fireTargetEvent(this, event); } catch (e) {
      if (g.console && typeof g.console.error === 'function') { try { g.console.error('xhr listener failed: ' + String(e && e.stack || e)); } catch (_) {} }
    }
  };
  PageXMLHttpRequest.prototype.open = function (method, url, async) {
    this._method = String(method || 'GET').toUpperCase();
    this._url = pageResolveUrl(url);
    this._async = async === undefined ? true : Boolean(async);
    this._headers = []; this._respHeaders = []; this.readyState = 1;
    this._fire('readystatechange');
  };
  PageXMLHttpRequest.prototype.setRequestHeader = function (name, value) {
    if (this.readyState !== 1) fail('InvalidStateError', 'XHR is not opened');
    this._headers.push([String(name), String(value)]);
  };
  PageXMLHttpRequest.prototype.overrideMimeType = function (mime) { this._mime = String(mime); };
  PageXMLHttpRequest.prototype.getResponseHeader = function (name) {
    if (this.readyState < 2) return null;
    var wanted = String(name).toLowerCase();
    for (var i = 0; i < this._respHeaders.length; i++) if (String(this._respHeaders[i][0]).toLowerCase() === wanted) return this._respHeaders[i][1];
    return null;
  };
  PageXMLHttpRequest.prototype.getAllResponseHeaders = function () {
    if (this.readyState < 2) return '';
    var rows = [];
    for (var i = 0; i < this._respHeaders.length; i++) rows.push(this._respHeaders[i][0] + ': ' + this._respHeaders[i][1] + '\r\n');
    return rows.join('');
  };
  PageXMLHttpRequest.prototype.abort = function () { this._aborted = true; this.readyState = 0; this._fire('abort'); this._fire('loadend'); };
  PageXMLHttpRequest.prototype.send = function (body) {
    var selfXhr = this;
    if (this.readyState !== 1) fail('InvalidStateError', 'XHR is not opened');
    var bodyB64 = null;
    if (body !== null && body !== undefined) {
      if (typeof body === 'string') bodyB64 = b64FromText(body);
      else if (Object.prototype.toString.call(body) === '[object ArrayBuffer]') bodyB64 = b64FromBytes(new Uint8Array(body));
      else if (body && typeof body.byteLength === 'number' && body.buffer) bodyB64 = b64FromBytes(new Uint8Array(body.buffer, body.byteOffset || 0, body.byteLength));
      else bodyB64 = b64FromText(String(body));
    }
    this._fire('loadstart');
    var finish = function () {
      if (selfXhr._aborted) return;
      var reply;
      try {
        reply = pageNetSync({ url: selfXhr._url, method: selfXhr._method, headers: selfXhr._headers, bodyBase64: bodyB64, credentials: 'include' });
      } catch (e) { reply = { ok: false, error: String(e && e.message || e) }; }
      if (!reply || !reply.ok) {
        selfXhr.readyState = 4; selfXhr.status = 0; selfXhr._fire('readystatechange');
        selfXhr._fire('error'); selfXhr._fire('loadend');
        return;
      }
      var bytesHelper = function () { return bytesFromB64(reply.bytesBase64); };
      selfXhr.status = reply.status; selfXhr.statusText = reply.statusText || '';
      selfXhr.responseURL = reply.url || selfXhr._url;
      selfXhr._respHeaders = reply.headers || [];
      selfXhr.readyState = 2; selfXhr._fire('readystatechange');
      selfXhr.readyState = 3; selfXhr._fire('readystatechange');
      if (selfXhr.responseType === 'arraybuffer') {
        selfXhr.response = bytesHelper().buffer; selfXhr.responseText = '';
      } else if (selfXhr.responseType === 'blob') {
        selfXhr.response = new Blob([bytesHelper()], { type: selfXhr._mime || 'application/octet-stream' }); selfXhr.responseText = '';
      } else {
        var text = (reply.body !== undefined && reply.body !== null) ? reply.body : textFromB64(reply.bytesBase64);
        selfXhr.responseText = text; selfXhr.response = text;
      }
      selfXhr.readyState = 4; selfXhr._fire('readystatechange');
      selfXhr._fire('load'); selfXhr._fire('loadend');
    };
    if (this._async) { g.setTimeout(finish, 0); } else { finish(); }
  };
  g.XMLHttpRequest = PageXMLHttpRequest;
  g.fetch = function fetch(input, init) {
    var url = pageResolveUrl(typeof input === 'string' ? input : input && input.url || input);
    var method = (init && init.method || 'GET').toUpperCase();
    var headers = [];
    if (init && init.headers) {
      if (Array.isArray(init.headers)) headers = init.headers;
      else Object.keys(init.headers).forEach(function (k) { headers.push([k, init.headers[k]]); });
    }
    var bodyB64 = null;
    if (init && init.body != null) {
      var b = init.body;
      if (typeof b === 'string') bodyB64 = b64FromText(b);
      else if (Object.prototype.toString.call(b) === '[object ArrayBuffer]') bodyB64 = b64FromBytes(new Uint8Array(b));
      else if (b && typeof b.byteLength === 'number' && b.buffer) bodyB64 = b64FromBytes(new Uint8Array(b.buffer, b.byteOffset || 0, b.byteLength));
      else bodyB64 = b64FromText(String(b));
    }
    return new Promise(function (resolve, reject) {
      var reply;
      try { reply = pageNetSync({ url: url, method: method, headers: headers, bodyBase64: bodyB64, credentials: 'include' }); }
      catch (e) { reject(new Error(String(e && e.message || e))); return; }
      if (!reply || !reply.ok) { reject(new Error(reply && reply.error || 'network error')); return; }
      var text = (reply.body !== undefined && reply.body !== null) ? reply.body : textFromB64(reply.bytesBase64);
      var headerLookup = {};
      (reply.headers || []).forEach(function (pair) { headerLookup[String(pair[0]).toLowerCase()] = pair[1]; });
      resolve({
        ok: reply.status >= 200 && reply.status < 300, status: reply.status, statusText: reply.statusText || '',
        url: reply.url || url, headers: { get: function (n) { return headerLookup[String(n).toLowerCase()] || null; } },
        text: function () { return Promise.resolve(text); },
        json: function () { return Promise.resolve().then(function () { return JSON.parse(text); }); },
        arrayBuffer: function () { return Promise.resolve(bytesFromB64(reply.bytesBase64).buffer); },
        clone: function () { return this; }
      });
    });
  };

  // Computed style fallback for public Guest runtime
  if (typeof g.getComputedStyle !== 'function') {
    var computedStyleDefaults = {
      display: 'block', position: 'static', visibility: 'visible', opacity: '1',
      color: 'rgb(0, 0, 0)', 'background-color': 'rgba(0, 0, 0, 0)',
      'font-size': '16px', 'font-weight': '400', 'font-style': 'normal', 'font-family': 'Arial',
      'line-height': 'normal', 'letter-spacing': 'normal', 'text-align': 'left',
      'overflow-x': 'visible', 'overflow-y': 'visible', 'z-index': 'auto',
      'box-sizing': 'content-box', width: '0px', height: '0px',
      top: 'auto', right: 'auto', bottom: 'auto', left: 'auto',
      'margin-top': '0px', 'margin-right': '0px', 'margin-bottom': '0px', 'margin-left': '0px',
      'padding-top': '0px', 'padding-right': '0px', 'padding-bottom': '0px', 'padding-left': '0px',
      'border-top-width': '0px', 'border-right-width': '0px', 'border-bottom-width': '0px', 'border-left-width': '0px',
      'flex-direction': 'row', 'justify-content': 'normal', 'align-items': 'normal',
      transform: 'none', 'pointer-events': 'auto', cursor: 'auto'
    };
    var computedStyleCamel = {};
    Object.keys(computedStyleDefaults).forEach(function (kebab) {
      var camel = kebab.replace(/-([a-z])/g, function (_, ch) { return ch.toUpperCase(); });
      computedStyleCamel[kebab] = kebab;
      computedStyleCamel[camel] = kebab;
    });
    function styleNameToKebab(name) {
      var text = String(name);
      return computedStyleCamel[text] || text.replace(/[A-Z]/g, function (m) { return '-' + m.toLowerCase(); });
    }
    function inlineStyleMap(element) {
      var values = {};
      try {
        var text = element && typeof element.getAttribute === 'function' ? String(element.getAttribute('style') || '') : '';
        var parts = text.split(';');
        for (var i = 0; i < parts.length; i++) {
          var colon = parts[i].indexOf(':');
          if (colon > 0) values[parts[i].slice(0, colon).trim().toLowerCase()] = parts[i].slice(colon + 1).trim();
        }
      } catch (_) {}
      return values;
    }
    function computedStyleLookup(element, name) {
      var kebab = styleNameToKebab(name);
      var inline = inlineStyleMap(element);
      if (Object.prototype.hasOwnProperty.call(inline, kebab) && inline[kebab] !== '') return inline[kebab];
      if (Object.prototype.hasOwnProperty.call(computedStyleDefaults, kebab)) return computedStyleDefaults[kebab];
      return '';
    }
    function pageGetComputedStyle(element) {
      var base = {
        getPropertyValue: function (name) { return computedStyleLookup(element, name); },
        getPropertyPriority: function () { return ''; },
        setProperty: function () {},
        removeProperty: function () { return ''; },
        cssText: ''
      };
      Object.keys(computedStyleDefaults).forEach(function (kebab) {
        var camel = kebab.replace(/-([a-z])/g, function (_, ch) { return ch.toUpperCase(); });
        Object.defineProperty(base, kebab, { configurable: true, enumerable: true, get: function () { return computedStyleLookup(element, kebab); } });
        if (!(camel in base)) {
          Object.defineProperty(base, camel, { configurable: true, enumerable: true, get: function () { return computedStyleLookup(element, camel); } });
        }
      });
      try {
        if (typeof Proxy === 'function') {
          return new Proxy(base, {
            get: function (target, prop) {
              if (typeof prop === 'string' && !(prop in target)) {
                var value = computedStyleLookup(element, prop);
                if (value !== '') return value;
              }
              return target[prop];
            }
          });
        }
      } catch (_) {}
      return base;
    }
    g.getComputedStyle = function getComputedStyle(element, pseudo) { return pageGetComputedStyle(element, pseudo); };
  }

  // Install
  if (typeof g.name !== 'string') g.name = '';
  g.MessagePort = MessagePort;
  g.MessageChannel = MessageChannel;
  g.Worker = ChuzzWorker;
  if (frameInfo) {
    g.postMessage = function postMessage(message, options, transfer) { postToFrame(frameInfo.self, message, options, transfer); };
    Object.defineProperty(g, 'frames', { configurable: true, writable: true, value: ownFrames });
    Object.defineProperty(g, 'length', { configurable: true, get: function () { return frameChildren(frameInfo.self).length; } });
    if (frameInfo.parent !== null && frameInfo.parent !== undefined) {
      g.parent = windowFor(frameInfo.parent);
      g.top = windowFor(frameInfo.top);
    }
    if (typeof g.document !== 'undefined' && g.document && typeof g.document.addEventListener === 'function') {
      g.document.addEventListener('DOMContentLoaded', function () {
        if (typeof g.setTimeout === 'function') g.setTimeout(deliverFrameMessages, 0);
      });
    }
  }
  __chuzzChannelsRegisterPump(pump);
})(globalThis);
