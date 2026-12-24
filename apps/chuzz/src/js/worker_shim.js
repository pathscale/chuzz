(function (g) {
  'use strict';
  function fail(name, message) { var error = new Error(message); error.name = name; throw error; }
  function logError(prefix, error) {
    if (g.console && typeof g.console.error === 'function') {
      try { g.console.error(prefix + ' ' + String(error && error.stack || error)); } catch (_) {}
    }
  }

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

  // Structured clone wire (v2), matching the page shim
  function encode(root) {
    var seen = [], nodes = [];
    function walk(v, depth) {
      if (depth > 64) fail('DataCloneError', 'Structured clone depth exceeded');
      if (v === null) return { t: 'null' };
      var ty = typeof v;
      if (ty === 'undefined') return { t: 'undef' };
      if (ty === 'boolean' || ty === 'string') return { t: ty, v: v };
      if (ty === 'number') return { t: 'num', v: String(v) };
      if (ty !== 'object') fail('DataCloneError', 'Value cannot be cloned');
      var existing = seen.indexOf(v);
      if (existing !== -1) return { t: 'ref', i: existing };
      seen.push(v);
      var index = seen.length - 1;
      var tag = Object.prototype.toString.call(v);
      if (Array.isArray(v)) {
        var items = [];
        for (var k = 0; k < v.length; k++) items.push(walk(v[k], depth + 1));
        nodes[index] = { t: 'array', len: v.length, items: items };
        return { t: 'ref', i: index };
      }
      if (tag === '[object ArrayBuffer]') {
        var bytes = []; var u = new Uint8Array(v);
        for (var j = 0; j < u.length; j++) bytes.push(u[j]);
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
      var props = [];
      Object.keys(v).forEach(function (key) { props.push([key, walk(v[key], depth + 1)]); });
      nodes[index] = { t: 'object', props: props };
      return { t: 'ref', i: index };
    }
    var top = walk(root, 0);
    return JSON.stringify({ v: 2, top: top, nodes: nodes });
  }
  function decode(wire) {
    var graph = JSON.parse(wire);
    if (!graph || graph.v !== 2 || !Array.isArray(graph.nodes)) fail('DataCloneError', 'Invalid structured clone graph');
    var values = new Array(graph.nodes.length);
    var viewTypes = {
      Uint8Array: g.Uint8Array, Uint8ClampedArray: g.Uint8ClampedArray, Int8Array: g.Int8Array,
      Uint16Array: g.Uint16Array, Int16Array: g.Int16Array, Uint32Array: g.Uint32Array,
      Int32Array: g.Int32Array, Float32Array: g.Float32Array, Float64Array: g.Float64Array,
      DataView: g.DataView
    };
    graph.nodes.forEach(function (node, i) {
      if (!node || typeof node !== 'object') fail('DataCloneError', 'Invalid clone node');
      if (node.t === 'array') values[i] = new Array(node.len);
      else if (node.t === 'object') values[i] = {};
      else if (node.t === 'buffer') {
        var b = new ArrayBuffer(node.bytes.length);
        var u = new Uint8Array(b);
        for (var j = 0; j < node.bytes.length; j++) u[j] = node.bytes[j];
        values[i] = b;
      } else if (node.t !== 'view') fail('DataCloneError', 'Unknown clone node');
    });
    function read(ref) {
      if (!ref || typeof ref !== 'object') fail('DataCloneError', 'Invalid clone reference');
      if (ref.t === 'ref') return values[ref.i];
      if (ref.t === 'null') return null;
      if (ref.t === 'undef') return undefined;
      if (ref.t === 'boolean' || ref.t === 'string') return ref.v;
      if (ref.t === 'num') return Number(ref.v);
      fail('DataCloneError', 'Invalid clone primitive');
    }
    graph.nodes.forEach(function (node, i) {
      if (node.t === 'array') { for (var k = 0; k < node.items.length; k++) values[i][k] = read(node.items[k]); }
      else if (node.t === 'object') { for (var p = 0; p < node.props.length; p++) values[i][node.props[p][0]] = read(node.props[p][1]); }
    });
    graph.nodes.forEach(function (node, i) {
      if (node.t !== 'view') return;
      var C = viewTypes[node.name];
      if (!C) fail('DataCloneError', 'Unsupported typed view: ' + node.name);
      var buffer = read(node.buf);
      if (Object.prototype.toString.call(buffer) !== '[object ArrayBuffer]') fail('DataCloneError', 'Invalid typed view buffer');
      if (node.name === 'DataView') values[i] = new DataView(buffer, node.off, node.len);
      else values[i] = new C(buffer, node.off, node.len / C.BYTES_PER_ELEMENT);
    });
    return read(graph.top);
  }

  // Bytes / base64 / text helpers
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
  function netSync(request) {
    return JSON.parse(__chuzzWorkerNetSync(JSON.stringify(request)));
  }
  function resolveUrl(url) {
    var raw = String(url);
    if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw)) return raw;
    try { if (typeof URL === 'function' && g.__chuzzWorkerBase) return new URL(raw, g.__chuzzWorkerBase).href; } catch (_) {}
    if (raw.charAt(0) === '/' && g.__chuzzWorkerBase) {
      var m = /^([a-zA-Z][a-zA-Z0-9+.-]*:\/\/[^\/]+)/.exec(g.__chuzzWorkerBase);
      if (m) return m[1] + raw;
    }
    return raw;
  }

  // CSPRNG-only crypto.getRandomValues
  if (!g.crypto || typeof g.crypto.getRandomValues !== 'function') {
    g.crypto = {
      getRandomValues: function (arr) {
        if (!arr || (arr.byteLength === undefined && arr.length === undefined)) {
          fail('TypeMismatchError', 'The argument must be an integer typed array');
        }
        var n = arr.byteLength !== undefined ? arr.byteLength : arr.length;
        if (n > 65536) fail('QuotaExceededError', 'The requested byte length exceeds 65536');
        var bytes = __chuzzWorkerRandom(n);
        if (arr.buffer) {
          var view = new Uint8Array(arr.buffer, arr.byteOffset || 0, n);
          for (var i = 0; i < n; i++) view[i] = bytes[i];
        } else {
          for (var j = 0; j < n; j++) arr[j] = bytes[j];
        }
        return arr;
      },
      randomUUID: function () {
        var b = __chuzzWorkerRandom(16).slice();
        b[6] = (b[6] & 15) | 64;
        b[8] = (b[8] & 63) | 128;
        var s = '';
        for (var i = 0; i < 16; i++) s += (b[i] + 256).toString(16).slice(1);
        return s.slice(0, 8) + '-' + s.slice(8, 12) + '-' + s.slice(12, 16) + '-' + s.slice(16, 20) + '-' + s.slice(20);
      }
    };
  }

  // Coherent WorkerNavigator userAgentData
  if (g.navigator && !g.navigator.userAgentData && g.navigator.__chuzzUaHints) {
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

  // MessagePorts and MessageChannel (platform-backed)
  var PortEnvelope = '__chuzzPortTransfer';
  function platformCall(op) {
    var raw = __chuzzWorkerPlatformCall(JSON.stringify(op));
    if (raw === null || raw === undefined) return null;
    return JSON.parse(raw);
  }
  var ports = Object.create(null);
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
    if (!moved.length) { platformCall({ op: 'port-post', id: this._id, wire: encode(message) }); return; }
    var ids = moved.map(function (port) { return port._id; });
    var envelope = {}; envelope[PortEnvelope] = ids; envelope.data = message;
    var wire = encode(envelope);
    platformCall({ op: 'port-release', ports: ids });
    try { platformCall({ op: 'port-post', id: this._id, wire: wire }); }
    catch (error) { platformCall({ op: 'port-adopt', ports: ids }); throw error; }
    moved.forEach(function (port) { port._closed = true; delete ports[port._id]; });
  };
  MessagePort.prototype.start = function () {
    if (this._closed) fail('InvalidStateError', 'MessagePort is closed');
    this._started = true;
    platformCall({ op: 'port-start', id: this._id });
  };
  MessagePort.prototype.close = function () {
    if (this._closed) return;
    this._closed = true;
    delete ports[this._id];
    platformCall({ op: 'port-close', id: this._id });
  };
  MessagePort.prototype.addEventListener = function (type, callback) { addListener(this, type, callback); };
  MessagePort.prototype.removeEventListener = function (type, callback) { removeListener(this, type, callback); };
  MessagePort.prototype.dispatchEvent = function (event) { fireTargetEvent(this, event); return !event.defaultPrevented; };
  function MessageChannel() {
    if (!(this instanceof MessageChannel)) fail('TypeError', "Failed to construct 'MessageChannel': use new");
    var id = Number(platformCall({ op: 'port-pair' }));
    this.port1 = new MessagePort(id);
    this.port2 = new MessagePort(id + 1);
  }
  g.MessagePort = MessagePort;
  g.MessageChannel = MessageChannel;
  function unpackEnvelope(wire) {
    var data = decode(wire);
    var received = [];
    if (data && typeof data === 'object' && Array.isArray(data[PortEnvelope])) {
      var ids = data[PortEnvelope].filter(function (id) { return typeof id === 'number'; });
      platformCall({ op: 'port-adopt', ports: ids });
      data = data.data;
      received = ids.map(function (id) { return ports[id] || new MessagePort(id); });
    }
    return { data: data, ports: received };
  }
  function dispatchPortDelivery(port, wire) {
    var unpacked;
    try { unpacked = unpackEnvelope(wire); } catch (error) { logError('worker port decode failed:', error); return; }
    var event = new Event('message');
    Object.defineProperty(event, 'data', { value: unpacked.data, configurable: true, enumerable: true, writable: true });
    Object.defineProperty(event, 'origin', { value: '', configurable: true, enumerable: true });
    Object.defineProperty(event, 'ports', { value: unpacked.ports, configurable: true, enumerable: true });
    try { fireTargetEvent(port, event); } catch (error) { logError('worker port handler failed:', error); }
  }

  // Worker messaging
  g.postMessage = function postMessage(message, transfer) {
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
    if (!moved.length) { __chuzzWorkerPost(encode(message)); return; }
    var ids = moved.map(function (port) { return port._id; });
    var envelope = {}; envelope[PortEnvelope] = ids; envelope.data = message;
    var wire = encode(envelope);
    platformCall({ op: 'port-release', ports: ids });
    try { __chuzzWorkerPost(wire); }
    catch (error) { platformCall({ op: 'port-adopt', ports: ids }); throw error; }
    moved.forEach(function (port) { port._closed = true; delete ports[port._id]; });
  };
  g.close = function close() {};
  g.importScripts = function importScripts() {
    for (var i = 0; i < arguments.length; i++) {
      var url = resolveUrl(arguments[i]);
      var reply = netSync({ url: url, method: 'GET', headers: [], bodyBase64: null, credentials: 'include', noCors: 'script' });
      if (!reply || !reply.ok) fail('NetworkError', 'importScripts failed: ' + url + ' ' + (reply && reply.error));
      if (reply.status < 200 || reply.status >= 300) fail('NetworkError', 'importScripts status ' + reply.status + ': ' + url);
      var code = (reply.body !== undefined && reply.body !== null) ? reply.body : textFromB64(reply.bytesBase64);
      eval(code);
    }
  };
  function pump() {
    var deliveries = [];
    try { deliveries = platformCall({ op: 'port-read' }) || []; } catch (error) { logError('worker port read failed:', error); }
    for (var d = 0; d < deliveries.length; d++) {
      var delivery = deliveries[d];
      if (!delivery || typeof delivery.id !== 'number') continue;
      var port = ports[delivery.id] || new MessagePort(delivery.id);
      dispatchPortDelivery(port, delivery.wire);
    }
    var wires = JSON.parse(__chuzzWorkerRead());
    for (var i = 0; i < wires.length; i++) {
      var unpacked;
      try { unpacked = unpackEnvelope(wires[i]); } catch (e) { logError('worker decode failed:', e); continue; }
      var event = new Event('message');
      Object.defineProperty(event, 'data', { value: unpacked.data, configurable: true, enumerable: true, writable: true });
      Object.defineProperty(event, 'origin', { value: '', configurable: true, enumerable: true });
      Object.defineProperty(event, 'lastEventId', { value: '', configurable: true, enumerable: true });
      Object.defineProperty(event, 'ports', { value: unpacked.ports, configurable: true, enumerable: true });
      try { g.dispatchEvent(event); } catch (e) { logError('worker message handler failed:', e); }
    }
  }
  __chuzzWorkerRegisterPump(pump);

  // XMLHttpRequest over the host network bridge
  function XMLHttpRequest() {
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
  XMLHttpRequest.UNSENT = XMLHttpRequest.prototype.UNSENT = 0;
  XMLHttpRequest.OPENED = XMLHttpRequest.prototype.OPENED = 1;
  XMLHttpRequest.HEADERS_RECEIVED = XMLHttpRequest.prototype.HEADERS_RECEIVED = 2;
  XMLHttpRequest.LOADING = XMLHttpRequest.prototype.LOADING = 3;
  XMLHttpRequest.DONE = XMLHttpRequest.prototype.DONE = 4;
  XMLHttpRequest.prototype.addEventListener = function (type, fn) { addListener(this, type, fn); };
  XMLHttpRequest.prototype.removeEventListener = function (type, fn) { removeListener(this, type, fn); };
  XMLHttpRequest.prototype._fire = function (type) {
    var event = { type: type, target: this, currentTarget: this };
    try { fireTargetEvent(this, event); } catch (e) { logError('xhr listener failed:', e); }
  };
  XMLHttpRequest.prototype.open = function (method, url, async) {
    this._method = String(method || 'GET').toUpperCase();
    this._url = resolveUrl(url);
    this._async = async === undefined ? true : Boolean(async);
    this._headers = []; this._respHeaders = []; this.readyState = 1;
    this._fire('readystatechange');
  };
  XMLHttpRequest.prototype.setRequestHeader = function (name, value) {
    if (this.readyState !== 1) fail('InvalidStateError', 'XHR is not opened');
    this._headers.push([String(name), String(value)]);
  };
  XMLHttpRequest.prototype.overrideMimeType = function (mime) { this._mime = String(mime); };
  XMLHttpRequest.prototype.getResponseHeader = function (name) {
    if (this.readyState < 2) return null;
    var wanted = String(name).toLowerCase();
    for (var i = 0; i < this._respHeaders.length; i++) if (String(this._respHeaders[i][0]).toLowerCase() === wanted) return this._respHeaders[i][1];
    return null;
  };
  XMLHttpRequest.prototype.getAllResponseHeaders = function () {
    if (this.readyState < 2) return '';
    var rows = [];
    for (var i = 0; i < this._respHeaders.length; i++) rows.push(this._respHeaders[i][0] + ': ' + this._respHeaders[i][1] + '\r\n');
    return rows.join('');
  };
  XMLHttpRequest.prototype.abort = function () { this._aborted = true; this.readyState = 0; this._fire('abort'); this._fire('loadend'); };
  XMLHttpRequest.prototype.send = function (body) {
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
        reply = netSync({ url: selfXhr._url, method: selfXhr._method, headers: selfXhr._headers, bodyBase64: bodyB64, credentials: 'include' });
      } catch (e) { reply = { ok: false, error: String(e && e.message || e) }; }
      if (!reply || !reply.ok) {
        selfXhr.readyState = 4; selfXhr.status = 0; selfXhr._fire('readystatechange');
        selfXhr._fire('error'); selfXhr._fire('loadend');
        return;
      }
      selfXhr.status = reply.status; selfXhr.statusText = reply.statusText || '';
      selfXhr.responseURL = reply.url || selfXhr._url;
      selfXhr._respHeaders = reply.headers || [];
      selfXhr.readyState = 2; selfXhr._fire('readystatechange');
      selfXhr.readyState = 3; selfXhr._fire('readystatechange');
      if (selfXhr.responseType === 'arraybuffer') {
        selfXhr.response = bytesFromB64(reply.bytesBase64).buffer; selfXhr.responseText = '';
      } else if (selfXhr.responseType === 'blob') {
        selfXhr.response = new Blob([bytesFromB64(reply.bytesBase64)], { type: selfXhr._mime || 'application/octet-stream' }); selfXhr.responseText = '';
      } else {
        var text = (reply.body !== undefined && reply.body !== null) ? reply.body : textFromB64(reply.bytesBase64);
        selfXhr.responseText = text; selfXhr.response = text;
      }
      selfXhr.readyState = 4; selfXhr._fire('readystatechange');
      selfXhr._fire('load'); selfXhr._fire('loadend');
    };
    if (this._async) { setTimeout(finish, 0); } else { finish(); }
  };
  g.XMLHttpRequest = XMLHttpRequest;
  g.fetch = function fetch(input, init) {
    var url = resolveUrl(typeof input === 'string' ? input : input && input.url || input);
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
      try { reply = netSync({ url: url, method: method, headers: headers, bodyBase64: bodyB64, credentials: 'include' }); }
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
})(globalThis);
