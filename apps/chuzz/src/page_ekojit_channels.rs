use std::sync::Arc;

use blitz_script_ekojit::{EkojitDocument, PageSource};

const SOURCE: &str = r#"(function (g) {
  'use strict';
  var broadcasts = Object.create(null), ports = Object.create(null), locks = Object.create(null);
  var broadcastCount = 0, startedPortCount = 0, lockCount = 0;
  var frameMessageListenerCount = 0;
  var nextLock = 1;
  var CLONE_LIMIT = 16 * 1024 * 1024;
  var OP_BROADCAST_READ = '{"op":"broadcast-read"}';
  var OP_FRAME_READ = '{"op":"frame-read"}';
  var OP_PORT_READ = '{"op":"port-read"}';
  var hasOwn = Object.prototype.hasOwnProperty;
  var isArray = Array.isArray;
  var isFiniteNum = Number.isFinite;
  var isInt = Number.isInteger;
  var isSafeInt = Number.isSafeInteger;
  var getProto = Object.getPrototypeOf;
  var objKeys = Object.keys;
  var objProto = Object.prototype;
  var VIEW_TYPES = [[Uint8Array,'Uint8Array'],[Uint8ClampedArray,'Uint8ClampedArray'],[Int8Array,'Int8Array'],[Uint16Array,'Uint16Array'],[Int16Array,'Int16Array'],[Uint32Array,'Uint32Array'],[Int32Array,'Int32Array'],[Float32Array,'Float32Array'],[Float64Array,'Float64Array'],[DataView,'DataView']];
  var VIEW_CTORS = { Uint8Array: Uint8Array, Uint8ClampedArray: Uint8ClampedArray, Int8Array: Int8Array, Uint16Array: Uint16Array, Int16Array: Int16Array, Uint32Array: Uint32Array, Int32Array: Int32Array, Float32Array: Float32Array, Float64Array: Float64Array, DataView: DataView };
  function call(op) {
    return JSON.parse(__chuzzPlatformCall(JSON.stringify(op)));
  }
  function callVoid(op) {
    __chuzzPlatformCall(JSON.stringify(op));
  }
  function callReadList(rawOp) {
    var raw = __chuzzPlatformCall(rawOp);
    return raw === '[]' ? null : JSON.parse(raw);
  }
  function fail(name, message) { var error = new Error(message); error.name = name; throw error; }
  function encode(root) {
    if (root === null) return 'Jnull';
    var rootType = typeof root;
    if (rootType === 'undefined') return 'U';
    if (rootType === 'boolean') return root ? 'Jtrue' : 'Jfalse';
    if (rootType === 'string') {
      if (root.length > CLONE_LIMIT) fail('DataCloneError', 'Structured clone limit exceeded');
      var strWire = 'J' + JSON.stringify(root);
      if (strWire.length > CLONE_LIMIT) fail('DataCloneError', 'Structured clone limit exceeded');
      return strWire;
    }
    if (rootType === 'number') {
      return isFiniteNum(root)
        ? 'J' + String(root)
        : '{"v":1,"top":["number-special",' + JSON.stringify(String(root)) + '],"nodes":[]}';
    }
    if (rootType !== 'object') fail('DataCloneError', 'Value cannot be cloned');
    // Fast JSON-native wire format for acyclic plain objects/arrays with no
    // shared references, undefined values, sparse holes, or special built-ins.
    var fastSeen1 = null, fastSeenSet = null, fastNodes = 0, fastBudget = 0;
    function isJsonSafe(val, depth) {
      if (depth > 256) return false;
      fastBudget += 1;
      if (fastBudget > CLONE_LIMIT) return false;
      if (val === null) return true;
      var t = typeof val;
      if (t === 'string' || t === 'boolean') return true;
      if (t === 'number') return isFiniteNum(val);
      if (t !== 'object') return false;
      if (fastSeenSet !== null) {
        if (fastSeenSet.has(val)) return false;
        fastSeenSet.add(val);
      } else if (fastSeen1 === null) {
        fastSeen1 = val;
      } else {
        if (val === fastSeen1) return false;
        fastSeenSet = new Set();
        fastSeenSet.add(fastSeen1);
        fastSeenSet.add(val);
      }
      fastNodes += 1;
      if (fastNodes >= 100000) return false;
      if (typeof val.toJSON === 'function') return false;
      var i, len;
      if (isArray(val)) {
        len = val.length;
        for (i = 0; i < len; i++) {
          var el = val[i];
          if (el === undefined || !isJsonSafe(el, depth + 1)) return false;
        }
        return true;
      }
      var p = getProto(val);
      if (p !== objProto && p !== null) return false;
      var ks = objKeys(val);
      len = ks.length;
      for (i = 0; i < len; i++) {
        var k = ks[i];
        if (k === '__proto__') return false;
        fastBudget += k.length;
        if (fastBudget > CLONE_LIMIT) return false;
        var v = val[k];
        if (v === undefined || !isJsonSafe(v, depth + 1)) return false;
      }
      return true;
    }
    if (isJsonSafe(root, 0)) {
      var fastWire = 'J' + JSON.stringify(root);
      if (fastWire.length > CLONE_LIMIT) fail('DataCloneError', 'Structured clone limit exceeded');
      return fastWire;
    }
    var refMap = new Map(), nodes = [], refCount = 0, budget = 0;
    function visit(value) {
      budget += 1;
      if (budget > CLONE_LIMIT) fail('DataCloneError', 'Structured clone limit exceeded');
      if (value === null) return ['null'];
      var type = typeof value;
      if (type === 'undefined') return ['undefined'];
      if (type === 'boolean') return ['boolean', value];
      if (type === 'string') return ['string', value];
      if (type === 'number') return isFiniteNum(value) ? ['number', value] : ['number-special', String(value)];
      if (type !== 'object') fail('DataCloneError', 'Value cannot be cloned');
      var index = refMap.get(value);
      if (index !== undefined) return ['ref', index];
      if (refCount >= 100000) fail('DataCloneError', 'Structured clone node limit exceeded');
      index = refCount++; refMap.set(value, index); nodes.push(null);
      var node;
      if (isArray(value)) {
        var entries = [], alen = value.length;
        node = ['array', alen, entries];
        for (var i = 0; i < alen; i++) {
          var elem = value[i];
          if (elem !== undefined || hasOwn.call(value, i)) entries.push([i, visit(elem)]);
        }
      } else if (value instanceof Map) {
        var mapEntries = [];
        node = ['map', mapEntries];
        value.forEach(function (v, k) { mapEntries.push([visit(k), visit(v)]); });
      } else if (value instanceof Set) {
        var setEntries = [];
        node = ['set', setEntries];
        value.forEach(function (v) { setEntries.push(visit(v)); });
      } else if (value instanceof ArrayBuffer) {
        var bytes = new Uint8Array(value), byteLen = bytes.length, out = new Array(byteLen);
        for (var b = 0; b < byteLen; b++) out[b] = bytes[b];
        node = ['buffer', out];
      } else if (ArrayBuffer.isView(value)) {
        var viewName = null;
        for (var brand = 0; brand < VIEW_TYPES.length; brand++) {
          if (value instanceof VIEW_TYPES[brand][0]) { viewName = VIEW_TYPES[brand][1]; break; }
        }
        if (viewName === null) fail('DataCloneError', 'Unsupported typed view');
        node = ['view', viewName, visit(value.buffer), value.byteOffset, value.byteLength];
      } else {
        var proto = getProto(value);
        if (proto !== objProto && proto !== null) fail('DataCloneError', 'Unsupported structured clone object');
        var objEntries = [];
        node = ['object', objEntries];
        var keys = objKeys(value);
        for (var k = 0; k < keys.length; k++) {
          var key = keys[k];
          budget += key.length;
          if (budget > CLONE_LIMIT) fail('DataCloneError', 'Structured clone limit exceeded');
          objEntries.push([key, visit(value[key])]);
        }
      }
      nodes[index] = node; return ['ref', index];
    }
    var top = visit(root), wire = JSON.stringify({ v: 1, top: top, nodes: nodes });
    if (wire.length > CLONE_LIMIT) fail('DataCloneError', 'Structured clone limit exceeded');
    return wire;
  }
  function decode(wire) {
    var first = wire.charCodeAt(0);
    if (first === 74) return JSON.parse(wire.slice(1));
    if (first === 85 && wire.length === 1) return undefined;
    var graph = JSON.parse(wire);
    if (!graph || graph.v !== 1 || !isArray(graph.nodes) || graph.nodes.length > 100000) fail('DataCloneError', 'Invalid structured clone graph');
    var graphNodes = graph.nodes, nodeCount = graphNodes.length;
    var values = nodeCount ? new Array(nodeCount) : null;
    function read(ref) {
      if (!isArray(ref)) fail('DataCloneError', 'Invalid structured clone reference');
      var tag = ref[0];
      if (tag === 'ref') { if (!values || !isInt(ref[1]) || !values[ref[1]]) fail('DataCloneError', 'Invalid structured clone reference'); return values[ref[1]]; }
      if (tag === 'null') return null;
      if (tag === 'undefined') return undefined;
      if (tag === 'boolean' || tag === 'string' || tag === 'number') return ref[1];
      if (tag === 'number-special') return ref[1] === 'NaN' ? NaN : ref[1] === 'Infinity' ? Infinity : -Infinity;
      fail('DataCloneError', 'Invalid structured clone primitive');
    }
    if (!nodeCount) return read(graph.top);
    var hasView = false, hasContainer = false, i, node, kind;
    for (i = 0; i < nodeCount; i++) {
      node = graphNodes[i];
      if (!isArray(node)) fail('DataCloneError', 'Invalid structured clone node');
      kind = node[0];
      if (kind === 'array') {
        if (!isSafeInt(node[1]) || node[1] < 0 || node[1] > 10000000 || !isArray(node[2])) fail('DataCloneError', 'Invalid sparse array node');
        values[i] = new Array(node[1]);
        hasContainer = true;
      } else if (kind === 'object') {
        values[i] = {};
        hasContainer = true;
      } else if (kind === 'map') {
        values[i] = new Map();
        hasContainer = true;
      } else if (kind === 'set') {
        values[i] = new Set();
        hasContainer = true;
      } else if (kind === 'buffer') {
        if (!isArray(node[1]) || node[1].length > 16777216) fail('DataCloneError', 'Invalid buffer node');
        values[i] = new Uint8Array(node[1]).buffer;
      } else if (kind === 'view') {
        hasView = true;
      } else {
        fail('DataCloneError', 'Unknown structured clone node');
      }
    }
    if (hasView) {
      for (i = 0; i < nodeCount; i++) {
        node = graphNodes[i];
        if (node[0] !== 'view') continue;
        var C = VIEW_CTORS[node[1]], ref = node[2];
        if (!C || !isArray(ref) || ref[0] !== 'ref' || !isInt(ref[1]) || ref[1] < 0 || ref[1] >= nodeCount || !(values[ref[1]] instanceof ArrayBuffer)) fail('DataCloneError', 'Invalid typed view buffer');
        var buffer = values[ref[1]], offset = node[3], length = node[4];
        if (!isSafeInt(offset) || !isSafeInt(length) || offset < 0 || length < 0 || offset + length > buffer.byteLength) fail('DataCloneError', 'Invalid typed view bounds');
        try { values[i] = C === DataView ? new DataView(buffer, offset, length) : new C(buffer, offset, length / C.BYTES_PER_ELEMENT); }
        catch (_) { fail('DataCloneError', 'Invalid typed view alignment'); }
      }
    }
    if (hasContainer) {
      for (i = 0; i < nodeCount; i++) {
        node = graphNodes[i];
        kind = node[0];
        var target = values[i], pairs, j, pair;
        if (kind === 'array') {
          var seen = null, prevIdx = -1;
          pairs = node[2];
          for (j = 0; j < pairs.length; j++) {
            pair = pairs[j];
            if (!isArray(pair)) fail('DataCloneError', 'Invalid sparse array entry');
            var idx = pair[0];
            if (!isSafeInt(idx) || idx < 0 || idx >= node[1]) fail('DataCloneError', 'Invalid sparse array entry');
            if (idx > prevIdx) {
              prevIdx = idx;
            } else {
              if (seen === null) {
                seen = Object.create(null);
                for (var s = 0; s < j; s++) seen[pairs[s][0]] = true;
              }
              if (seen[idx]) fail('DataCloneError', 'Invalid sparse array entry');
              seen[idx] = true;
            }
            target[idx] = read(pair[1]);
          }
        } else if (kind === 'object') {
          pairs = node[1];
          for (j = 0; j < pairs.length; j++) {
            pair = pairs[j];
            var prop = pair[0], val = read(pair[1]);
            if (prop === '__proto__') Object.defineProperty(target, prop, { value: val, enumerable: true, writable: true, configurable: true });
            else target[prop] = val;
          }
        } else if (kind === 'map') {
          pairs = node[1];
          for (j = 0; j < pairs.length; j++) { pair = pairs[j]; target.set(read(pair[0]), read(pair[1])); }
        } else if (kind === 'set') {
          pairs = node[1];
          for (j = 0; j < pairs.length; j++) target.add(read(pairs[j]));
        }
      }
    }
    return read(graph.top);
  }
  // A MessagePort event's origin is empty; a BroadcastChannel event carries the
  // page's origin, which a document without one reports as 'null'.
  function pageOrigin() { try { return g.location && g.location.origin || 'null'; } catch (_) { return 'null'; } }
  function eventFor(target, data) { return { type: 'message', data: data, target: target, currentTarget: target, origin: target._isPort === true ? '' : pageOrigin(), ports: [] }; }
  function dispatch(target, event) {
    var rawList = target._listeners.message, firstError = null;
    if (rawList) {
      var rlen = rawList.length;
      if (rlen === 1) {
        var fn0 = rawList[0];
        try { if (typeof fn0 === 'function') fn0.call(target, event); else if (fn0 && typeof fn0.handleEvent === 'function') fn0.handleEvent(event); }
        catch (error) { firstError = error; }
      } else if (rlen > 1) {
        var list = rawList.slice();
        for (var i = 0; i < rlen; i++) {
          var fn = list[i];
          try { if (typeof fn === 'function') fn.call(target, event); else if (fn && typeof fn.handleEvent === 'function') fn.handleEvent(event); }
          catch (error) { if (!firstError) firstError = error; }
        }
      }
    }
    var onmsg = target.onmessage;
    if (typeof onmsg === 'function') {
      try { onmsg.call(target, event); }
      catch (error) { if (!firstError) firstError = error; }
    }
    if (firstError) {
      if (g.console && typeof g.console.error === 'function') {
        try { g.console.error('Uncaught (in channel listener) ' + String(firstError && firstError.stack || firstError)); } catch (_) {}
      }
      Promise.resolve().then(function () { throw firstError; });
    }
  }
  function add(target, type, callback) { if (typeof callback !== 'function' && !(callback && typeof callback.handleEvent === 'function')) return; (target._listeners[type] || (target._listeners[type] = [])).push(callback); }
  function remove(target, type, callback) { var list = target._listeners[type] || []; target._listeners[type] = list.filter(function (item) { return item !== callback; }); }
  function BroadcastChannel(name) {
    if (!new.target) fail('TypeError', "Failed to construct 'BroadcastChannel': use new");
    this.name = String(name); this.onmessage = null; this._listeners = Object.create(null); this._closed = false;
    this._id = Number(call({ op: 'broadcast-open', name: this.name })); broadcasts[this._id] = this; broadcastCount++;
  }
  BroadcastChannel.prototype.postMessage = function (message, transfer) {
    if (this._closed) fail('InvalidStateError', 'BroadcastChannel is closed');
    if (transfer != null && (!isArray(transfer) || transfer.length)) fail('DataCloneError', 'Transfer ownership is not supported');
    __chuzzPlatformCall('{"op":"broadcast-post","id":' + this._id + ',"wire":' + JSON.stringify(encode(message)) + '}');
  };
  BroadcastChannel.prototype.close = function () { if (this._closed) return; this._closed = true; delete broadcasts[this._id]; broadcastCount--; __chuzzPlatformCall('{"op":"broadcast-close","id":' + this._id + '}'); };
  BroadcastChannel.prototype.addEventListener = function (type, callback) { if (type === 'message') add(this, type, callback); };
  BroadcastChannel.prototype.removeEventListener = function (type, callback) { if (type === 'message') remove(this, type, callback); };
  function MessagePort(id) { this._id = id; this._isPort = true; this._closed = false; this._started = false; this._localPeer = null; this._localQueue = null; this._localScheduled = false; this.onmessage = null; this._listeners = Object.create(null); ports[id] = this; }
  function cloneLocal(value) {
    if (value === null || value === undefined) return value;
    var t = typeof value;
    if (t === 'boolean' || t === 'number' || t === 'string' || t === 'bigint') return value;
    return decode(encode(value));
  }
  function scheduleLocalPort(port) {
    if (port._localScheduled || !port._started || port._closed || !port._localQueue || !port._localQueue.length) return;
    port._localScheduled = true;
    g.setTimeout(function () {
      port._localScheduled = false;
      var q = port._localQueue;
      if (!port._started || port._closed || !q || !q.length) return;
      var count = q.length;
      if (count === 1) {
        var item = q[0];
        q.length = 0;
        dispatch(port, eventFor(port, item));
        return;
      }
      var batch = q.splice(0, count);
      for (var i = 0; i < count && port._started && !port._closed; i++) {
        dispatch(port, eventFor(port, batch[i]));
      }
    }, 0);
  }
  function flushLocalToNative(target, sender) {
    var q = target._localQueue;
    target._localQueue = null;
    if (!q || !q.length || !sender || sender._closed) return;
    for (var i = 0; i < q.length; i++) {
      __chuzzPlatformCall('{"op":"port-post","id":' + sender._id + ',"wire":' + JSON.stringify(encode(q[i])) + '}');
    }
  }
  function severLocalPort(port) {
    var peer = port._localPeer;
    if (peer) {
      port._localPeer = null;
      peer._localPeer = null;
      flushLocalToNative(port, peer);
      flushLocalToNative(peer, port);
    }
    port._localQueue = null;
  }
  MessagePort.prototype._severLocal = function () { severLocalPort(this); };
  Object.defineProperty(MessagePort.prototype, 'onmessage', {
    get: function () { return this._onmessage || null; },
    set: function (callback) { this._onmessage = callback; if (typeof callback === 'function') this.start(); }
  });
  // Ports in the transfer list travel as ids in an envelope: released here,
  // adopted by whichever realm reads the message from the peer port.
  var PortEnvelope = '__chuzzPortTransfer';
  MessagePort.prototype.postMessage = function (message, transfer) {
    if (this._closed) fail('InvalidStateError', 'MessagePort is closed');
    if (transfer !== null && typeof transfer === 'object' && !isArray(transfer) && !(Symbol.iterator in transfer)) transfer = transfer.transfer;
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
    if (!moved.length) {
      var peer = this._localPeer;
      if (peer && !peer._closed) {
        peer._localQueue.push(cloneLocal(message));
        scheduleLocalPort(peer);
        return;
      }
      __chuzzPlatformCall('{"op":"port-post","id":' + this._id + ',"wire":' + JSON.stringify(encode(message)) + '}');
      return;
    }
    for (var s = 0; s < moved.length; s++) severLocalPort(moved[s]);
    var ids = [];
    for (var m = 0; m < moved.length; m++) ids.push(moved[m]._id);
    var envelope = {}; envelope[PortEnvelope] = ids; envelope.data = message;
    var wire = encode(envelope);
    callVoid({ op: 'port-release', ports: ids });
    try { __chuzzPlatformCall('{"op":"port-post","id":' + this._id + ',"wire":' + JSON.stringify(wire) + '}'); }
    catch (error) { callVoid({ op: 'port-adopt', ports: ids }); throw error; }
    for (var c = 0; c < moved.length; c++) {
      var p = moved[c];
      if (p._started) { p._started = false; startedPortCount--; }
      p._closed = true; delete ports[p._id];
    }
  };
  function portEvent(port, data) {
    var event = { type: 'message', data: data, target: port, currentTarget: port, origin: '', ports: [] };
    if (data && typeof data === 'object' && isArray(data[PortEnvelope])) {
      var rawIds = data[PortEnvelope], ids = [];
      for (var i = 0; i < rawIds.length; i++) if (typeof rawIds[i] === 'number') ids.push(rawIds[i]);
      callVoid({ op: 'port-adopt', ports: ids });
      event.data = data.data;
      var received = new Array(ids.length);
      for (var j = 0; j < ids.length; j++) received[j] = ports[ids[j]] || new MessagePort(ids[j]);
      event.ports = received;
    }
    return event;
  }
  MessagePort.prototype.start = function () { if (this._closed) fail('InvalidStateError', 'MessagePort is closed'); if (!this._started) { this._started = true; startedPortCount++; } scheduleLocalPort(this); __chuzzPlatformCall('{"op":"port-start","id":' + this._id + '}'); };
  MessagePort.prototype.close = function () { if (this._closed) return; severLocalPort(this); this._closed = true; if (this._started) { this._started = false; startedPortCount--; } delete ports[this._id]; __chuzzPlatformCall('{"op":"port-close","id":' + this._id + '}'); };
  MessagePort.prototype.addEventListener = function (type, callback) { if (type === 'message') add(this, type, callback); };
  MessagePort.prototype.removeEventListener = function (type, callback) { if (type === 'message') remove(this, type, callback); };
  function MessageChannel() { if (!new.target) fail('TypeError', "Failed to construct 'MessageChannel': use new"); var id = Number(call({ op: 'port-pair' })); this.port1 = new MessagePort(id); this.port2 = new MessagePort(id + 1); this.port1._localPeer = this.port2; this.port2._localPeer = this.port1; this.port1._localQueue = []; this.port2._localQueue = []; }
  g.BroadcastChannel = BroadcastChannel; g.MessagePort = MessagePort; g.MessageChannel = MessageChannel;
  if (!g.navigator) g.navigator = {};
  if (!g.navigator.locks) g.navigator.locks = {};
  g.navigator.locks.request = function (name, options, callback) {
    if (typeof options === 'function') { callback = options; options = {}; }
    options = options || {};
    if (typeof callback !== 'function') return Promise.reject(new TypeError('Lock callback must be a function'));
    var mode = options.mode || 'exclusive';
    if (mode !== 'exclusive' && mode !== 'shared') return Promise.reject(new TypeError('Invalid lock mode'));
    var signal = options.signal;
    if (signal && signal.aborted) return Promise.reject(signal.reason || new Error('Lock request aborted'));
    var id = nextLock++;
    var request;
    try { request = call({ op: 'lock-request', name: String(name), shared: mode === 'shared', available: !!options.ifAvailable, steal: !!options.steal }); }
    catch (error) { return Promise.reject(error); }
    if (request === null) return Promise.resolve().then(function () { return callback(null); });
    id = Number(request);
    return new Promise(function (resolve, reject) {
      var entry = { id: id, name: String(name), mode: mode, callback: callback, resolve: resolve, reject: reject, started: false, done: false, signal: signal, abort: null };
      locks[id] = entry; lockCount++;
      if (signal && typeof signal.addEventListener === 'function') {
        entry.abort = function () {
          if (entry.started || entry.done) return;
          if (Number(call({ op: 'lock-state', id: id })) === 1) return;
          try { __chuzzPlatformCall('{"op":"lock-cancel","id":' + id + '}'); } catch (_) { }
          entry.done = true; if (locks[id]) { delete locks[id]; lockCount--; } reject(signal.reason || new Error('Lock request aborted'));
        };
        signal.addEventListener('abort', entry.abort, { once: true });
      }
    });
  };
  g.navigator.locks.query = function () { return Promise.resolve(call({ op: 'lock-query' })); };
  // Frames: this window's browsing context and WindowProxy stand-ins for the
  // others in its page. A frame's proxy is one object per context, so
  // event.source === iframe.contentWindow holds.
  var frameInfo = null;
  try { frameInfo = call({ op: 'frame-info' }); } catch (_) { frameInfo = null; }
  var frameProxies = Object.create(null);
  function postToFrame(context, message, options, transfer) {
    var targetOrigin = options;
    if (options !== null && typeof options === 'object') { targetOrigin = options.targetOrigin; transfer = options.transfer; }
    targetOrigin = targetOrigin === undefined ? '/' : String(targetOrigin);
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
    for (var s = 0; s < moved.length; s++) severLocalPort(moved[s]);
    var wire = encode(message);
    var movedIds = [];
    for (var m = 0; m < moved.length; m++) movedIds.push(moved[m]._id);
    callVoid({ op: 'frame-post', target: context, wire: wire, targetOrigin: targetOrigin, ports: movedIds });
    // The ports now belong to the receiving window: this side is neutered.
    for (var c = 0; c < moved.length; c++) {
      var p = moved[c];
      if (p._started) { p._started = false; startedPortCount--; }
      p._closed = true; delete ports[p._id];
    }
  }
  function windowFor(context) {
    if (context == null || !frameInfo) return null;
    if (context === frameInfo.self) return g;
    var proxy = frameProxies[context];
    if (proxy) return proxy;
    var base = {};
    var self = function () { return proxy; };
    Object.defineProperties(base, {
      postMessage: { value: function postMessage(message, options, transfer) { postToFrame(context, message, options, transfer); } },
      window: { get: self }, self: { get: self }, frames: { get: self },
      parent: { get: function () { return context === frameInfo.top ? proxy : windowFor(frameParent(context)); } },
      top: { get: function () { return windowFor(frameInfo.top); } },
      closed: { value: false },
      length: { get: function () { return frameChildren(context).length; } },
      opener: { value: null },
      focus: { value: function focus() {} }, blur: { value: function blur() {} }, close: { value: function close() {} }
    });
    // Child frames by index or name, as window[i] and window.frames[name] find them.
    proxy = typeof Proxy === 'function' ? new Proxy(base, { get: function (target, key) {
      if (typeof key !== 'string' || key in target) return target[key];
      var children = frameChildren(context);
      if (/^(?:0|[1-9][0-9]*)$/.test(key)) { var child = children[Number(key)]; return child ? windowFor(child.context) : undefined; }
      for (var i = 0; i < children.length; i++) if (children[i].name === key) return windowFor(children[i].context);
      return undefined;
    } }) : base;
    frameProxies[context] = proxy;
    return proxy;
  }
  function frameChildren(context) { return call({ op: 'frame-children', context: context }) || []; }
  // Only this frame's own parent chain is known here; others report the top.
  function frameParent(context) { return context === frameInfo.self ? frameInfo.parent : frameInfo.top; }
  if (typeof g.name !== 'string') g.name = '';
  if (frameInfo) {
    g.postMessage = function postMessage(message, options, transfer) { postToFrame(frameInfo.self, message, options, transfer); };
    var ownFramesBase = {};
    var ownFrames = typeof Proxy === 'function' ? new Proxy(ownFramesBase, { get: function (target, key) {
      if (typeof key === 'string') {
        if (key in target) return target[key];
        var children = frameChildren(frameInfo.self);
        if (key === 'length') return children.length;
        if (/^(?:0|[1-9][0-9]*)$/.test(key)) { var child = children[Number(key)]; return child ? windowFor(child.context) : undefined; }
        for (var i = 0; i < children.length; i++) if (children[i].name === key) return windowFor(children[i].context);
      }
      return g[key];
    } }) : g;
    Object.defineProperty(g, 'frames', { configurable: true, writable: true, value: ownFrames });
    Object.defineProperty(g, 'length', { configurable: true, get: function () { return frameChildren(frameInfo.self).length; } });
    if (frameInfo.parent != null) {
      g.parent = windowFor(frameInfo.parent);
      g.top = windowFor(frameInfo.top);
      g.frameElement = null;
    }
  }
  var IFrame = g.HTMLIFrameElement;
  if (IFrame && IFrame.prototype && typeof g.__ekojitIframeNode === 'function') {
    Object.defineProperty(IFrame.prototype, 'contentWindow', { configurable: true, get: function () {
      if (this.isConnected === false) return null;
      if (isBlankFrame(this)) return blankWindowFor(this);
      if (!frameInfo) return null;
      var node = g.__ekojitIframeNode(this);
      var fname = (typeof this.getAttribute === 'function' ? this.getAttribute('name') : this.name) || '';
      return node == null ? null : windowFor(call({ op: 'frame-child', node: node, name: fname }));
    } });
    var origSetAttr = g.Element && g.Element.prototype && g.Element.prototype.setAttribute;
    if (typeof origSetAttr === 'function') {
      IFrame.prototype.setAttribute = function setAttribute(attr, value) {
        var res = origSetAttr.call(this, attr, value);
        if (frameInfo && String(attr).toLowerCase() === 'name' && value) {
          var node = g.__ekojitIframeNode(this);
          if (node != null) call({ op: 'frame-child', node: node, name: String(value) });
        }
        return res;
      };
    }
    var nameDesc = Object.getOwnPropertyDescriptor(IFrame.prototype, 'name');
    if (!nameDesc || nameDesc.configurable) {
      Object.defineProperty(IFrame.prototype, 'name', {
        configurable: true,
        get: function () { return (typeof this.getAttribute === 'function' ? this.getAttribute('name') : '') || ''; },
        set: function (value) {
          if (typeof this.setAttribute === 'function') this.setAttribute('name', String(value));
        }
      });
    }
    // Cross-origin documents are not reachable; same-origin access needs one
    // heap per page, which realms do not share.
    Object.defineProperty(IFrame.prototype, 'contentDocument', { configurable: true, get: function () { return null; } });
  }
  // An iframe with no src shows about:blank: same-origin, with no document of
  // its own here. Its window inherits this realm's built-ins, which is what
  // scripts read from it (a clean JSON or Array), and has no document, so a
  // write meant for the frame cannot land in this page.
  var blankWindows = typeof WeakMap === 'function' ? new WeakMap() : null;
  var blankElements = typeof WeakMap === 'function' ? new WeakMap() : null;
  var blankWindowProto = null;
  var blankSrcRe = /^\s*(?:about:blank)?\s*$/i;
  // The globals a blank frame's window reads from this realm.
  var blankGlobals = ['Object', 'Function', 'Array', 'String', 'Number', 'Boolean', 'Symbol', 'BigInt',
    'Date', 'RegExp', 'Error', 'TypeError', 'RangeError', 'SyntaxError', 'ReferenceError', 'EvalError', 'URIError',
    'AggregateError', 'JSON', 'Math', 'Reflect', 'Proxy', 'Promise', 'Map', 'Set', 'WeakMap', 'WeakSet', 'WeakRef',
    'FinalizationRegistry', 'ArrayBuffer', 'SharedArrayBuffer', 'DataView', 'Atomics', 'Int8Array', 'Uint8Array',
    'Uint8ClampedArray', 'Int16Array', 'Uint16Array', 'Int32Array', 'Uint32Array', 'Float32Array', 'Float64Array',
    'BigInt64Array', 'BigUint64Array', 'Intl', 'WebAssembly', 'parseInt', 'parseFloat', 'isNaN', 'isFinite',
    'encodeURI', 'encodeURIComponent', 'decodeURI', 'decodeURIComponent', 'escape', 'unescape', 'NaN', 'Infinity',
    'undefined', 'eval', 'structuredClone', 'TextEncoder', 'TextDecoder', 'URL', 'URLSearchParams', 'atob', 'btoa',
    'crypto', 'Crypto', 'SubtleCrypto', 'CryptoKey', 'performance', 'Event', 'CustomEvent', 'MessageEvent',
    'ErrorEvent', 'EventTarget', 'DOMException', 'AbortController', 'AbortSignal', 'Blob', 'File', 'FileReader',
    'FormData', 'Headers', 'Request', 'Response', 'fetch', 'XMLHttpRequest', 'MessageChannel', 'MessagePort',
    'BroadcastChannel', 'setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'queueMicrotask',
    'requestAnimationFrame', 'cancelAnimationFrame', 'getComputedStyle', 'matchMedia', 'navigator', 'console'];
  function makeGlobalGetter(name) { return function () { return g[name]; }; }
  function getBlankWindowProto() {
    if (blankWindowProto) return blankWindowProto;
    var proto = {};
    for (var i = 0; i < blankGlobals.length; i++) {
      var name = blankGlobals[i];
      Object.defineProperty(proto, name, { configurable: true, get: makeGlobalGetter(name) });
    }
    var getSelf = function () { return this; };
    Object.defineProperties(proto, {
      window: { get: getSelf }, self: { get: getSelf }, frames: { get: getSelf }, globalThis: { get: getSelf },
      parent: { get: function () { return g; } },
      top: { get: function () { return g.top; } },
      frameElement: { get: function () { return blankElements ? (blankElements.get(this) || null) : null; } },
      document: { value: null },
      closed: { value: false }, length: { value: 0 },
      postMessage: { value: function postMessage() {} },
      addEventListener: { value: function addEventListener() {} },
      removeEventListener: { value: function removeEventListener() {} },
      dispatchEvent: { value: function dispatchEvent() { return true; } },
      focus: { value: function focus() {} },
      blur: { value: function blur() {} },
      close: { value: function close() {} }
    });
    blankWindowProto = proto;
    return proto;
  }
  function isBlankFrame(element) {
    if (element.hasAttribute('srcdoc')) return false;
    var src = element.getAttribute('src');
    return src == null || src === '' || src === 'about:blank' || blankSrcRe.test(src);
  }
  function blankWindowFor(element) {
    var existing = blankWindows ? blankWindows.get(element) : element.__chuzzBlankWindow;
    if (existing) return existing;
    var blank = Object.create(getBlankWindowProto());
    if (blankElements) blankElements.set(blank, element);
    else Object.defineProperty(blank, 'frameElement', { get: function () { return element; } });
    if (blankWindows) blankWindows.set(element, blank);
    else Object.defineProperty(element, '__chuzzBlankWindow', { value: blank });
    return blank;
  }
  function deliverFrameMessages() {
    if (!frameInfo) return;
    var items = callReadList(OP_FRAME_READ);
    if (!items || !items.length) return;
    for (var i = 0; i < items.length; i++) {
      var item = items[i], type = 'message', data = null;
      try { data = decode(item.wire); } catch (_) { type = 'messageerror'; }
      var event = typeof g.MessageEvent === 'function' ? new g.MessageEvent(type, {}) : new g.Event(type);
      Object.defineProperty(event, 'data', { value: data, configurable: true });
      Object.defineProperty(event, 'origin', { value: item.origin, configurable: true });
      Object.defineProperty(event, 'source', { value: windowFor(item.source), configurable: true });
      Object.defineProperty(event, 'lastEventId', { value: '', configurable: true });
      var rawPorts = item.ports, received = [];
      if (rawPorts && rawPorts.length) {
        received = new Array(rawPorts.length);
        for (var j = 0; j < rawPorts.length; j++) received[j] = ports[rawPorts[j]] || new MessagePort(rawPorts[j]);
      }
      Object.defineProperty(event, 'ports', { value: received, configurable: true });
      g.dispatchEvent(event);
    }
  }
  if (g.document && typeof g.document.addEventListener === 'function') {
    g.document.addEventListener('DOMContentLoaded', function () {
      if (frameMessageListenerCount > 0 || typeof g.onmessage === 'function') {
        deliverFrameMessages();
      }
    });
  }
  if (typeof g.addEventListener === 'function') {
    var origAddEventListener = g.addEventListener;
    g.addEventListener = function (type, listener, options) {
      if (type === 'message' && listener) frameMessageListenerCount++;
      return origAddEventListener.apply(this, arguments);
    };
  }
  if (typeof g.removeEventListener === 'function') {
    var origRemoveEventListener = g.removeEventListener;
    g.removeEventListener = function (type, listener, options) {
      if (type === 'message' && listener && frameMessageListenerCount > 0) frameMessageListenerCount--;
      return origRemoveEventListener.apply(this, arguments);
    };
  }
  function pump() {
    var items, i, item;
    if (broadcastCount > 0) {
      items = callReadList(OP_BROADCAST_READ);
      if (items && items.length) {
        for (i = 0; i < items.length; i++) {
          item = items[i];
          var channel = broadcasts[item.id];
          if (channel && !channel._closed) dispatch(channel, eventFor(channel, decode(item.wire)));
        }
      }
    }
    if (frameMessageListenerCount > 0 || typeof g.onmessage === 'function') {
      deliverFrameMessages();
    }
    if (startedPortCount > 0) {
      items = callReadList(OP_PORT_READ);
      if (items && items.length) {
        for (i = 0; i < items.length; i++) {
          item = items[i];
          var port = ports[item.id];
          if (port && !port._closed) dispatch(port, portEvent(port, decode(item.wire)));
        }
      }
    }
    if (lockCount > 0) {
      var lockKeys = Object.keys(locks);
      for (i = 0; i < lockKeys.length; i++) {
        (function (key) {
          var entry = locks[key]; if (!entry || entry.done) return;
          var state = Number(call({ op: 'lock-state', id: entry.id }));
          if (state === 2 || state === 3) { entry.done = true; if (locks[key]) { delete locks[key]; lockCount--; } if (entry.signal && entry.abort) entry.signal.removeEventListener('abort', entry.abort); if (state === 2) { __chuzzPlatformCall('{"op":"lock-release","id":' + entry.id + '}'); entry.reject(new Error('Lock request was stolen')); } return; }
          if (state !== 1 || entry.started) return;
          entry.started = true; if (entry.signal && entry.abort) entry.signal.removeEventListener('abort', entry.abort);
          var lock = { name: entry.name, mode: entry.mode };
          Promise.resolve().then(function () { return entry.callback(lock); }).then(function (value) {
            if (entry.done) return; entry.done = true; __chuzzPlatformCall('{"op":"lock-release","id":' + entry.id + '}'); if (locks[key]) { delete locks[key]; lockCount--; } entry.resolve(value);
          }, function (error) {
            if (entry.done) return; entry.done = true; __chuzzPlatformCall('{"op":"lock-release","id":' + entry.id + '}'); if (locks[key]) { delete locks[key]; lockCount--; } entry.reject(error);
          });
        })(lockKeys[i]);
      }
    }
  }
  __chuzzChannelsRegisterPump(pump);
})(globalThis);"#;

pub(super) fn install(document: &mut EkojitDocument) -> Result<(), String> {
    static SOURCE_CACHE: std::sync::OnceLock<Arc<PageSource>> = std::sync::OnceLock::new();
    let source = Arc::clone(SOURCE_CACHE.get_or_init(|| {
        Arc::new(PageSource {
            text: Arc::from(SOURCE),
            url: Arc::from("chuzz:webapi-channels"),
        })
    }));
    document
        .eval_source(source)
        .map(|_| ())
        .map_err(|error| format!("Ekojit guest channel installation failed: {error}"))
}

#[cfg(test)]
mod tests {
    use crate::page_document::PageDocument;
    use crate::script_host::HostInstallContext;
    use blitz_dom::{Document, DocumentConfig};
    use std::sync::Arc;

    fn page(origin: &str) -> PageDocument {
        crate::install_crypto_provider();
        let base = url::Url::parse(origin).unwrap();
        let provider = crate::document_loader::NetProvider::new(None);
        let initiator = provider.browser_initiator(base.clone());
        let net = Arc::new(provider.for_document(base.clone(), &initiator));
        PageDocument::from_html(
            Arc::from("<!doctype html><html><body></body></html>"),
            DocumentConfig {
                base_url: Some(origin.into()),
                ..Default::default()
            },
            HostInstallContext {
                net,
                base: Some(base),
                deadline: std::time::Duration::from_secs(2),
                wake: crate::net_bridge::PageWake::default(),
                lifetime: blitz_dom::release::Teardown::new(),
                signal: blitz_traits::net::AbortSignal::default(),
                frame: None,
                session_backing: None,
            },
        )
        .unwrap()
    }

    #[test]
    fn guest_channels_deliver_cyclic_copies_with_origin_isolation() {
        let mut a = page("https://channels.invalid/");
        let mut b = page("https://channels.invalid/");
        let mut isolated = page("https://other-channels.invalid/");
        a.eval("globalThis.received=[];globalThis.channel=new BroadcastChannel('w37');channel.onmessage=e=>received.push(e.data);").unwrap();
        b.eval("globalThis.received=[];globalThis.channel=new BroadcastChannel('w37');channel.onmessage=e=>received.push(e.data);").unwrap();
        isolated.eval("globalThis.received=[];globalThis.channel=new BroadcastChannel('w37');channel.onmessage=e=>received.push(e.data);").unwrap();
        a.eval("const value={n:1};value.self=value;channel.postMessage(value);value.n=9;")
            .unwrap();
        for _ in 0..4 {
            a.poll(None);
            b.poll(None);
            isolated.poll(None);
        }
        assert_eq!(
            a.eval_json("received.length").unwrap(),
            serde_json::json!(0)
        );
        assert_eq!(
            isolated.eval_json("received.length").unwrap(),
            serde_json::json!(0)
        );
        assert_eq!(
            b.eval_json("received.length===1&&received[0].n===1&&received[0].self===received[0]")
                .unwrap(),
            serde_json::json!(true)
        );
        a.eval("globalThis.portValue=null;const pair=new MessageChannel();pair.port2.onmessage=e=>{portValue=e.data;};const item={n:3};item.self=item;pair.port1.postMessage(item);item.n=8;").unwrap();
        for _ in 0..4 {
            a.poll(None);
        }
        assert_eq!(
            a.eval_json("portValue.n===3&&portValue.self===portValue")
                .unwrap(),
            serde_json::json!(true)
        );
    }

    #[test]
    fn guest_locks_wait_for_callbacks_release_and_park_when_idle() {
        let mut a = page("https://locks-guest.invalid/");
        a.eval("globalThis.order=[];navigator.locks.request('w37',()=>{order.push(1);return 7;}).then(v=>order.push(v));navigator.locks.request('w37',()=>order.push(2));").unwrap();
        for _ in 0..12 {
            a.poll(None);
        }
        assert_eq!(
            a.eval_json("order.join(',')").unwrap(),
            serde_json::json!("1,7,2")
        );
        assert!(!a.poll(None), "idle channel pump reported work");
    }
}
