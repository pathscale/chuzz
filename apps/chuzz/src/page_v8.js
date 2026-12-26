// Small synchronous binding surface for classic-script comparison pages.
((dom, now) => {
  delete globalThis.__dom;
  delete globalThis.__now;
  globalThis.window = globalThis.self = globalThis;
  const startEpoch = Date.now();
  globalThis.performance = {
    now,
    timeOrigin: startEpoch,
    timing: { navigationStart: startEpoch },
    mark() {},
    measure() {},
    clearMarks() {},
    clearMeasures() {},
    getEntriesByType() { return []; },
    getEntriesByName() { return []; }
  };
  const href = dom("url");
  let parsedUrl;
  try {
    const m = /^([a-zA-Z][a-zA-Z0-9+.-]*:)\/\/([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/.exec(href);
    parsedUrl = m
      ? { protocol: m[1], host: m[2], hostname: m[2].split(":")[0], port: m[2].split(":")[1] || "", pathname: m[3] || "/", search: m[4] || "", hash: m[5] || "", origin: m[1] + "//" + m[2] }
      : { protocol: "https:", host: "", hostname: "", port: "", pathname: "/", search: "", hash: "", origin: "null" };
  } catch (_) {
    parsedUrl = { protocol: "https:", host: "", hostname: "", port: "", pathname: "/", search: "", hash: "", origin: "null" };
  }
  globalThis.location = Object.assign({ href, toString() { return this.href; }, assign() {}, replace() {}, reload() {} }, parsedUrl);
  globalThis.navigator = {
    userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    language: "en-US",
    languages: ["en-US", "en"],
    platform: "MacIntel",
    vendor: "Google Inc.",
    cookieEnabled: true,
    onLine: true,
    hardwareConcurrency: 8,
    sendBeacon() { return true; }
  };
  globalThis.screen = { width: 1440, height: 960, availWidth: 1440, availHeight: 960, colorDepth: 24, pixelDepth: 24 };
  globalThis.innerWidth = 1440;
  globalThis.innerHeight = 960;
  globalThis.outerWidth = 1440;
  globalThis.outerHeight = 960;
  globalThis.devicePixelRatio = 2;
  globalThis.console = globalThis.console || { log() {}, warn() {}, error() {}, info() {}, debug() {} };
  let nextTimerId = 1;
  globalThis.setTimeout = (fn) => { const id = nextTimerId++; return id; };
  globalThis.clearTimeout = () => {};
  globalThis.setInterval = () => nextTimerId++;
  globalThis.clearInterval = () => {};
  globalThis.requestAnimationFrame = () => nextTimerId++;
  globalThis.cancelAnimationFrame = () => {};
  globalThis.queueMicrotask = (fn) => { if (typeof fn === "function") Promise.resolve().then(fn); };
  globalThis.structuredClone = function structuredClone(value, seen = new WeakMap()) {
    if (value === null || typeof value !== "object") return value;
    if (seen.has(value)) return seen.get(value);
    if (value instanceof Date) return new Date(value.getTime());
    if (value instanceof RegExp) return new RegExp(value.source, value.flags);
    if (ArrayBuffer.isView(value)) return new value.constructor(value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength));
    if (value instanceof ArrayBuffer) return value.slice(0);
    if (Array.isArray(value)) {
      const out = [];
      seen.set(value, out);
      for (let i = 0; i < value.length; i++) out[i] = structuredClone(value[i], seen);
      return out;
    }
    if (value instanceof Map) {
      const out = new Map();
      seen.set(value, out);
      for (const [k, v] of value) out.set(structuredClone(k, seen), structuredClone(v, seen));
      return out;
    }
    if (value instanceof Set) {
      const out = new Set();
      seen.set(value, out);
      for (const v of value) out.add(structuredClone(v, seen));
      return out;
    }
    const out = {};
    seen.set(value, out);
    for (const k of Object.keys(value)) out[k] = structuredClone(value[k], seen);
    return out;
  };
  globalThis.fetch = () => Promise.resolve({ ok: false, status: 0, statusText: "", headers: new Map(), text: () => Promise.resolve(""), json: () => Promise.resolve({}), arrayBuffer: () => Promise.resolve(new ArrayBuffer(0)) });
  globalThis.matchMedia = (q) => ({ matches: false, media: String(q || ""), addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {} });
  globalThis.getComputedStyle = () => new Proxy({}, { get: (_, k) => (k === "getPropertyValue" ? () => "" : "") });
  globalThis.history = { length: 1, state: null, pushState() {}, replaceState() {}, back() {}, forward() {}, go() {} };
  globalThis.localStorage = globalThis.sessionStorage = {
    _m: new Map(),
    getItem(k) { return this._m.has(String(k)) ? this._m.get(String(k)) : null; },
    setItem(k, v) { this._m.set(String(k), String(v)); },
    removeItem(k) { this._m.delete(String(k)); },
    clear() { this._m.clear(); },
    get length() { return this._m.size; },
    key(i) { return Array.from(this._m.keys())[i] ?? null; }
  };
  class Event {
    constructor(type, init) {
      this.type = type;
      this.bubbles = Boolean(init && init.bubbles);
      this.cancelable = Boolean(init && init.cancelable);
      this.defaultPrevented = false;
    }
    preventDefault() { this.defaultPrevented = true; }
    stopPropagation() {}
    stopImmediatePropagation() {}
  }
  class CustomEvent extends Event {
    constructor(type, init) { super(type, init); this.detail = init ? init.detail : null; }
  }
  class EventTarget {
    #listeners = new Map();
    addEventListener(type, fn) {
      if (!this.#listeners.has(type)) this.#listeners.set(type, new Set());
      this.#listeners.get(type).add(fn);
    }
    removeEventListener(type, fn) { this.#listeners.get(type)?.delete(fn); }
    dispatchEvent(event) {
      event.target = event.currentTarget = this;
      this["on" + event.type]?.(event);
      for (const fn of this.#listeners.get(event.type) || []) fn.call(this, event);
      return !event.defaultPrevented;
    }
  }
  class NoopObserver { observe() {} unobserve() {} disconnect() {} takeRecords() { return []; } }
  class XMLHttpRequest extends EventTarget {
    static UNSENT = 0;
    static OPENED = 1;
    static HEADERS_RECEIVED = 2;
    static LOADING = 3;
    static DONE = 4;
    UNSENT = 0;
    OPENED = 1;
    HEADERS_RECEIVED = 2;
    LOADING = 3;
    DONE = 4;
    readyState = 0;
    status = 0;
    statusText = "";
    responseText = "";
    response = "";
    responseType = "";
    withCredentials = false;
    timeout = 0;
    open() { this.readyState = 1; }
    setRequestHeader() {}
    send() { this.readyState = 4; }
    abort() { this.readyState = 0; }
    getResponseHeader() { return null; }
    getAllResponseHeaders() { return ""; }
    overrideMimeType() {}
  }
  class AbortSignal extends EventTarget {
    aborted = false;
    reason = undefined;
    throwIfAborted() { if (this.aborted) throw this.reason ?? new Error("AbortError"); }
    static abort(reason) { const s = new AbortSignal(); s.aborted = true; s.reason = reason; return s; }
    static timeout() { return new AbortSignal(); }
    static any() { return new AbortSignal(); }
  }
  class AbortController {
    constructor() { this.signal = new AbortSignal(); }
    abort(reason) { this.signal.aborted = true; this.signal.reason = reason; this.signal.dispatchEvent(new Event("abort")); }
  }
  const nodes = new Map();
  class Element extends EventTarget {
    constructor(key) {
      super();
      this.key = key;
      this.nodeType = 1;
      this.style = Object.create(null);
      this.dataset = Object.create(null);
      this.classList = {
        add() {}, remove() {}, toggle() { return false; }, contains() { return false; }, replace() {}
      };
    }
    get tagName() { return dom("tag", this.key) ?? ""; }
    get nodeName() { return this.tagName; }
    get parentNode() { return null; }
    get parentElement() { return null; }
    get children() { return []; }
    get childNodes() { return []; }
    get firstChild() { return null; }
    get lastChild() { return null; }
    get nextSibling() { return null; }
    get previousSibling() { return null; }
    get innerHTML() { return dom("html", this.key); }
    set innerHTML(value) { dom("setHtml", this.key, value); }
    get textContent() { return dom("text", this.key); }
    set textContent(value) { dom("setText", this.key, value ?? ""); }
    get id() { return this.getAttribute("id") ?? ""; }
    set id(value) { this.setAttribute("id", value); }
    get className() { return this.getAttribute("class") ?? ""; }
    set className(value) { this.setAttribute("class", value); }
    get src() { return this.getAttribute("src") ?? ""; }
    set src(value) { this.setAttribute("src", value); }
    getAttribute(name) { return dom("attr", this.key, name); }
    setAttribute(name, value) { dom("setAttr", this.key, name, String(value)); }
    hasAttribute(name) { return this.getAttribute(name) !== null; }
    removeAttribute(name) { dom("setAttr", this.key, name, ""); }
    toggleAttribute(name, force) {
      const has = this.hasAttribute(name);
      if (force === undefined ? !has : Boolean(force)) {
        if (!has) this.setAttribute(name, "");
        return true;
      }
      if (has) this.removeAttribute(name);
      return false;
    }
    appendChild(child) { if (child && child.key !== undefined) dom("append", this.key, child.key); return child; }
    append(...items) {
      for (const item of items) {
        if (item && item.key !== undefined) this.appendChild(item);
        else if (typeof item === "string") this.textContent = (this.textContent || "") + item;
      }
    }
    prepend(...items) { this.append(...items); }
    insertBefore(child) { return this.appendChild(child); }
    removeChild(child) { return child; }
    remove() {}
    replaceWith() {}
    before() {}
    after() {}
    matches() { return false; }
    closest() { return null; }
    contains() { return false; }
    cloneNode() { return new Element(this.key); }
    querySelector(selector) { return wrap(dom("query", "", selector)); }
    querySelectorAll() { return []; }
    getElementsByTagName() { return []; }
    getBoundingClientRect() { return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
    click() { this.dispatchEvent(new Event("click")); }
  }
  function wrap(key) {
    if (key === null) return null;
    if (!nodes.has(key)) nodes.set(key, new Element(key));
    return nodes.get(key);
  }
  class Document extends EventTarget {
    readyState = "loading";
    cookie = "";
    visibilityState = "visible";
    hidden = false;
    currentScript = null;
    compatMode = "CSS1Compat";
    get documentElement() { return this.querySelector("html") ?? this.body; }
    get body() { return this.querySelector("body"); }
    get head() { return this.querySelector("head"); }
    get title() { return this.querySelector("title")?.textContent ?? ""; }
    set title(value) {
      const node = this.querySelector("title") ?? this.head.appendChild(this.createElement("title"));
      node.textContent = value;
    }
    createElement(tag) { return wrap(dom("create", "", tag)); }
    createElementNS(_ns, tag) { return this.createElement(tag); }
    createTextNode(text) { return { nodeType: 3, textContent: String(text ?? "") }; }
    createDocumentFragment() { return new Element("frag"); }
    getElementById(id) { return wrap(dom("id", "", id)); }
    querySelector(selector) { return wrap(dom("query", "", selector)); }
    querySelectorAll() { return []; }
    getElementsByTagName() { return []; }
    getElementsByClassName() { return []; }
    hasFocus() { return true; }
  }
  const events = new EventTarget();
  Object.assign(globalThis, {
    Event, CustomEvent, EventTarget, Element, HTMLElement: Element, Node: Element, Document,
    XMLHttpRequest, AbortController, AbortSignal,
    MutationObserver: NoopObserver, ResizeObserver: NoopObserver, IntersectionObserver: NoopObserver,
    PerformanceObserver: NoopObserver,
    document: new Document(),
    addEventListener: events.addEventListener.bind(events),
    removeEventListener: events.removeEventListener.bind(events),
    dispatchEvent: events.dispatchEvent.bind(events),
    __chuzzDispatch: (key, type) => wrap(key).dispatchEvent(new Event(type))
  });
})(__dom, __now);
