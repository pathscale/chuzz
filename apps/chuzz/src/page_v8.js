// Small synchronous binding surface for classic-script comparison pages.
((dom, now) => {
  delete globalThis.__dom;
  delete globalThis.__now;
  globalThis.window = globalThis.self = globalThis;
  globalThis.performance = { now };
  globalThis.location = { href: dom("url"), toString() { return this.href; } };
  class Event {
    constructor(type) { this.type = type; this.defaultPrevented = false; }
    preventDefault() { this.defaultPrevented = true; }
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
  const nodes = new Map();
  class Element extends EventTarget {
    constructor(key) { super(); this.key = key; }
    get innerHTML() { return dom("html", this.key); }
    set innerHTML(value) { dom("setHtml", this.key, value); }
    get textContent() { return dom("text", this.key); }
    set textContent(value) { dom("setText", this.key, value ?? ""); }
    get id() { return this.getAttribute("id") ?? ""; }
    set id(value) { this.setAttribute("id", value); }
    getAttribute(name) { return dom("attr", this.key, name); }
    setAttribute(name, value) { dom("setAttr", this.key, name, value); }
    appendChild(child) { dom("append", this.key, child.key); return child; }
    click() { this.dispatchEvent(new Event("click")); }
  }
  function wrap(key) {
    if (key === null) return null;
    if (!nodes.has(key)) nodes.set(key, new Element(key));
    return nodes.get(key);
  }
  class Document extends EventTarget {
    readyState = "loading";
    get body() { return this.querySelector("body"); }
    get head() { return this.querySelector("head"); }
    get title() { return this.querySelector("title")?.textContent ?? ""; }
    set title(value) {
      const node = this.querySelector("title") ?? this.head.appendChild(this.createElement("title"));
      node.textContent = value;
    }
    createElement(tag) { return wrap(dom("create", "", tag)); }
    getElementById(id) { return wrap(dom("id", "", id)); }
    querySelector(selector) { return wrap(dom("query", "", selector)); }
  }
  const events = new EventTarget();
  Object.assign(globalThis, { Event, EventTarget, Element, Document, document: new Document(),
    addEventListener: events.addEventListener.bind(events),
    removeEventListener: events.removeEventListener.bind(events),
    dispatchEvent: events.dispatchEvent.bind(events),
    __chuzzDispatch: (key, type) => wrap(key).dispatchEvent(new Event(type))
  });
})(__dom, __now);
