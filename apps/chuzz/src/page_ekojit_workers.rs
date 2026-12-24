//! Dedicated workers (HTML "Workers" section) on ekojit.
//!
//! `new Worker(url, { type })` runs the script in its own ekojit realm on a thread of the shared
//! `chuzz-worker` nagoya runtime. Messages cross as `ekojit::native::SerializedMessage`
//! (StructuredSerializeWithTransfer in the sending realm, StructuredDeserialize in the receiving
//! one): transferred ArrayBuffers move their bytes and are detached in the sender.
//!
//! Each realm runs on one Nagoya owner lane. Idle realms suspend until a message, timer,
//! or host completion wakes their task. The page side uses its realm poll hook's waker.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::poll_fn;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use blitz_dom::release::{ReleaseLease, Teardown};
use blitz_dom::{Document, DocumentConfig};
use blitz_script_ekojit::embedder::{HostHandle, HostValue, RealmHost};
use blitz_script_ekojit::{EkojitDocument, NativePageDefect, PageSource};
use blitz_traits::net::{Request, Url};
use ekojit::native::{NativeFailure, SerializedMessage};
use futures::future::{BoxFuture, FutureExt, WeakShared};
use nagoya::runtime::{LocalAdmissionError, LocalRuntime, LocalTask};

use crate::document_loader::NetProvider;

const PAGE_KEY: &str = "chuzz.page.workers";
const SCOPE_KEY: &str = "chuzz.worker.scope";
/// Owner lanes shared by dedicated worker realms.
const WORKER_THREADS: usize = 8;
const WORKER_STACK_BYTES: usize = 64 * 1024 * 1024;
const MAX_WORKERS: usize = 64;
const SCRIPT_DEADLINE: Duration = Duration::from_secs(30);
/// Each worker message is its own task: one per poll, so the realm runs its microtask checkpoint
/// between two messages (a listener added by a promise reaction sees the next message).
const MAX_EVENTS_PER_POLL: usize = 1;

fn runtime() -> &'static LocalRuntime {
    static RUNTIME: OnceLock<LocalRuntime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        nagoya::runtime::Runtime::builder()
            .workers(WORKER_THREADS)
            .label("chuzz-worker")
            .stack_size(WORKER_STACK_BYTES)
            .build_local(MAX_WORKERS / WORKER_THREADS)
    })
}

fn start_worker(start: WorkerStart) -> Result<LocalTask, NativeFailure> {
    static NEXT_LANE: AtomicUsize = AtomicUsize::new(0);
    let first_lane = NEXT_LANE.fetch_add(1, Ordering::Relaxed) % WORKER_THREADS;
    let runtime = runtime();
    let mut factory = move || run_worker(start);
    for offset in 0..WORKER_THREADS {
        let lane = (first_lane + offset) % WORKER_THREADS;
        match runtime.try_spawn_on(lane, factory) {
            Ok(task) => return Ok(task),
            Err(rejected) if rejected.reason == LocalAdmissionError::Full => {
                factory = rejected.factory;
            }
            Err(_) => return Err(refused("worker runtime unavailable")),
        }
    }
    Err(refused("worker limit"))
}

fn refused(message: &str) -> NativeFailure {
    NativeFailure::Refused(format!("CHUZZ_WORKER: {message}"))
}

fn utf16(text: &str) -> HostValue {
    HostValue::Utf16(text.encode_utf16().collect())
}

fn text_of(value: &HostValue) -> String {
    match value {
        HostValue::Utf16(units) => String::from_utf16_lossy(units),
        HostValue::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

/// Events a worker sends to the page that owns its Worker object.
enum ToPage {
    Message(SerializedMessage),
    Error {
        message: String,
        filename: String,
        line: u32,
        column: u32,
    },
    Console {
        level: String,
        message: String,
    },
    Closed,
}

/// The page's inbound queue, shared with every worker thread of that page.
struct PageInbox {
    events: Mutex<VecDeque<(u64, ToPage)>>,
    waker: Mutex<Option<Waker>>,
    page_wake: crate::net_bridge::PageWake,
}

impl PageInbox {
    fn push(&self, id: u64, event: ToPage) {
        if let Ok(mut events) = self.events.lock() {
            events.push_back((id, event));
        }
        if let Some(waker) = self.waker.lock().ok().and_then(|waker| waker.clone()) {
            waker.wake();
        } else {
            self.page_wake.wake();
        }
    }
}

/// A worker's inbox and the waker for its owner task.
#[derive(Default)]
struct WorkerInbox {
    messages: VecDeque<SerializedMessage>,
    terminated: bool,
    waker: Option<Waker>,
}

#[derive(Default)]
struct WorkerSignal {
    inbox: Mutex<WorkerInbox>,
}

impl WorkerSignal {
    fn post(&self, message: SerializedMessage) {
        let waker = {
            let Ok(mut inbox) = self.inbox.lock() else {
                return;
            };
            if inbox.terminated {
                return;
            }
            inbox.messages.push_back(message);
            inbox.waker.clone()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn terminate(&self) -> bool {
        let Ok(mut inbox) = self.inbox.lock() else {
            return false;
        };
        if inbox.terminated {
            return false;
        }
        inbox.terminated = true;
        inbox.messages.clear();
        inbox.waker = None;
        true
    }

    fn terminated(&self) -> bool {
        self.inbox.lock().map_or(true, |inbox| inbox.terminated)
    }

    /// Register readiness and take at most one message under the same lock.
    fn begin_turn(
        &self,
        waker: &Waker,
        receive: bool,
    ) -> Option<(Option<SerializedMessage>, bool)> {
        let mut inbox = self.inbox.lock().ok()?;
        if inbox.terminated {
            return None;
        }
        if inbox.waker.as_ref().is_none_or(|old| !old.will_wake(waker)) {
            inbox.waker = Some(waker.clone());
        }
        let message = if receive {
            inbox.messages.pop_front()
        } else {
            None
        };
        Some((message, !inbox.messages.is_empty()))
    }
}

// ---------------------------------------------------------------------------------------------
// Page side

const MAX_SCRIPT_URLS: usize = 16;
const MAX_SCRIPT_BYTES: usize = 4 * 1024 * 1024;

type ScriptResult = Result<Arc<str>, String>;
type ScriptLoad = BoxFuture<'static, ScriptResult>;

#[derive(Default)]
struct WorkerScriptCache {
    entries: Mutex<ScriptEntries>,
}

#[derive(Default)]
struct ScriptEntries {
    ready: VecDeque<(Url, Arc<str>)>,
    pending: HashMap<Url, WeakShared<ScriptLoad>>,
    bytes: usize,
}

impl WorkerScriptCache {
    async fn load(self: &Arc<Self>, net: &Arc<NetProvider>, url: &Url) -> ScriptResult {
        if !matches!(url.scheme(), "http" | "https") {
            return fetch_text(net, url).await.map(Arc::<str>::from);
        }
        let flight = {
            let mut entries = self.entries.lock().unwrap();
            if let Some((_, source)) = entries.ready.iter().find(|(key, _)| key == url) {
                return Ok(Arc::clone(source));
            }
            if let Some(flight) = entries.pending.get(url).and_then(WeakShared::upgrade) {
                flight
            } else {
                // The cache holds weak references so the last caller can cancel a load.
                entries
                    .pending
                    .retain(|_, flight| flight.upgrade().is_some());
                let cache = Arc::clone(self);
                let net = Arc::clone(net);
                let key = url.clone();
                let flight = async move {
                    let result = fetch_text(&net, &key).await.map(Arc::<str>::from);
                    cache.finish_load(key, &result);
                    result
                }
                .boxed()
                .shared();
                entries.pending.insert(
                    url.clone(),
                    flight.downgrade().expect("unpolled script load"),
                );
                flight
            }
        };
        flight.await
    }

    fn finish_load(&self, url: Url, result: &ScriptResult) {
        let mut entries = self.entries.lock().unwrap();
        entries.pending.remove(&url);
        if let Ok(source) = result
            && source.len() <= MAX_SCRIPT_BYTES
        {
            while entries.ready.len() >= MAX_SCRIPT_URLS
                || entries.bytes + source.len() > MAX_SCRIPT_BYTES
            {
                let (_, evicted) = entries.ready.pop_front().unwrap();
                entries.bytes -= evicted.len();
            }
            entries.bytes += source.len();
            entries.ready.push_back((url, Arc::clone(source)));
        }
    }
}

// The worker module graph uses the creator's provider and shared source cache.
struct WorkerModuleScripts {
    cache: Arc<WorkerScriptCache>,
    net: Arc<NetProvider>,
}

impl blitz_script::ScriptFetcher for WorkerModuleScripts {
    fn fetch(&self, url: &Url) -> Result<String, blitz_script::FetchError> {
        nagoya::block_on(self.cache.load(&self.net, url))
            .map(|text| text.to_string())
            .map_err(blitz_script::FetchError::InvalidData)
    }

    fn fetch_module_source(
        &self,
        url: &Url,
        _document_url: &Url,
    ) -> Option<blitz_script::ScriptFetchFuture> {
        // Keep file URL authorization and other schemes on fetch_for_document.
        if !matches!(url.scheme(), "http" | "https" | "data") {
            return None;
        }
        let cache = Arc::clone(&self.cache);
        let net = Arc::clone(&self.net);
        let url = url.clone();
        Some(Box::pin(async move {
            let source = cache
                .load(&net, &url)
                .await
                .map_err(blitz_script::FetchError::InvalidData)?;
            let limit = blitz_script::MAX_SCRIPT_BYTES;
            if source.len() > limit {
                return Err(blitz_script::FetchError::InvalidData(format!(
                    "script source exceeds {limit} bytes"
                )));
            }
            Ok(source.to_string())
        }))
    }
}

struct PageWorkers {
    cache: Arc<WorkerScriptCache>,
    net: Arc<NetProvider>,
    inbox: Arc<PageInbox>,
    lifetime: Arc<Teardown>,
    workers: RefCell<HashMap<u64, PageWorker>>,
    next_id: Cell<u64>,
    pump: RefCell<Option<HostHandle>>,
}

struct PageWorker {
    signal: Arc<WorkerSignal>,
    _task: LocalTask,
}

impl Drop for PageWorker {
    fn drop(&mut self) {
        self.signal.terminate();
        // Dropping the task requests owner-side cancellation.
    }
}

const PAGE_SOURCE: &str = r#"(function (g) {
  'use strict';
  var create = __chuzzWorkerCreate, post = __chuzzWorkerPost, end = __chuzzWorkerTerminate;
  var live = Object.create(null);
  function domError(name, message) {
    if (typeof DOMException === 'function') return new DOMException(message, name);
    var error = new Error(message); error.name = name; return error;
  }

  // MessagePorts in a transfer list travel as ids beside the message: the
  // sender releases them, the receiver adopts them and gets fresh port objects.
  var PortMessage = '__chuzzWorkerPorts';
  function platform(op) {
    var result = JSON.parse(__chuzzPlatformCall(JSON.stringify(op)));
    if (result && result.error) { var error = new Error(result.error); error.name = 'DataCloneError'; throw error; }
    return result && result.value;
  }
  function splitTransfer(list) {
    var moved = [], rest = [];
    (list || []).forEach(function (item) {
      if (typeof g.MessagePort === 'function' && item instanceof g.MessagePort) {
        if (item._closed) throw domError('DataCloneError', 'Only open MessagePorts can be transferred');
        if (moved.indexOf(item) !== -1) throw domError('DataCloneError', 'A port appears twice in the transfer list');
        moved.push(item);
      } else rest.push(item);
    });
    return { moved: moved, rest: rest };
  }
  function sendWithPorts(send, message, list) {
    var split = splitTransfer(list);
    if (!split.moved.length) return send(message, list);
    var ids = split.moved.map(function (port) { return port._id; });
    platform({ op: 'port-release', ports: ids });
    var envelope = {}; envelope[PortMessage] = ids; envelope.data = message;
    var outcome = send(envelope, split.rest);
    if (outcome !== true) { platform({ op: 'port-adopt', ports: ids }); return outcome; }
    split.moved.forEach(function (port) { port._closed = true; });
    return true;
  }
  function receivePorts(data) {
    if (!data || typeof data !== 'object' || !Array.isArray(data[PortMessage])) return { data: data, ports: [] };
    var ids = data[PortMessage].filter(function (id) { return typeof id === 'number'; });
    platform({ op: 'port-adopt', ports: ids });
    var Port = g.MessagePort;
    return { data: data.data, ports: typeof Port === 'function' ? ids.map(function (id) { return new Port(id); }) : [] };
  }
  function listen(target, type, callback) {
    if (typeof callback !== 'function' && !(callback && typeof callback.handleEvent === 'function')) return;
    var list = target._listeners[type] || (target._listeners[type] = []);
    if (list.indexOf(callback) < 0) list.push(callback);
  }
  function fire(target, event) {
    var handler = target['on' + event.type], list = (target._listeners[event.type] || []).slice();
    if (typeof handler === 'function') list.unshift(handler);
    list.forEach(function (callback) {
      try { if (typeof callback === 'function') callback.call(target, event); else callback.handleEvent(event); }
      catch (error) { Promise.resolve().then(function () { throw error; }); }
    });
  }
  function Worker(url, options) {
    if (!new.target) throw new TypeError("Failed to construct 'Worker': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    options = options == null ? {} : options;
    var type = options.type === undefined ? 'classic' : String(options.type);
    if (type !== 'classic' && type !== 'module') throw new TypeError("Failed to construct 'Worker': The provided value '" + type + "' is not a valid enum value of type WorkerType.");
    var href;
    try { href = new URL(String(url), g.location.href).href; }
    catch (_) { throw domError('SyntaxError', "Failed to construct 'Worker': The URL '" + String(url) + "' is invalid."); }
    if (!/^data:/.test(href) && new URL(href).origin !== g.location.origin) {
      throw domError('SecurityError', "Failed to construct 'Worker': Script at '" + href + "' cannot be accessed from origin '" + g.location.origin + "'.");
    }
    this._listeners = Object.create(null);
    this.onmessage = null; this.onmessageerror = null; this.onerror = null;
    this._id = create(href, type, options.name === undefined ? '' : String(options.name));
    live[this._id] = this;
  }
  Worker.prototype.postMessage = function (message, transfer) {
    var list = transfer;
    if (list !== undefined && list !== null && !Array.isArray(list)) {
      if (typeof list === 'object' && !(Symbol.iterator in list)) list = list.transfer;
      if (list !== undefined && list !== null) list = Array.from(list);
    }
    var id = this._id;
    var outcome = sendWithPorts(function (data, rest) { return post(id, data, rest === undefined ? null : rest); }, message, list);
    if (outcome !== true) throw domError('DataCloneError', "Failed to execute 'postMessage' on 'Worker': " + outcome);
  };
  Worker.prototype.terminate = function () {
    if (live[this._id]) { delete live[this._id]; end(this._id); }
  };
  Worker.prototype.addEventListener = function (type, callback) { listen(this, String(type), callback); };
  Worker.prototype.removeEventListener = function (type, callback) {
    var list = this._listeners[String(type)]; if (!list) return;
    var index = list.indexOf(callback); if (index >= 0) list.splice(index, 1);
  };
  Worker.prototype.dispatchEvent = function (event) { fire(this, event); return !event.defaultPrevented; };
  function deliver(id, kind, data, message, filename, line, column) {
    var worker = live[id];
    if (kind === 'console') { var log = console[message] || console.log; log.call(console, data); return; }
    if (kind === 'closed') { delete live[id]; return; }
    if (!worker) return;
    if (kind === 'message') {
      var received = receivePorts(data);
      fire(worker, { type: 'message', data: received.data, origin: '', lastEventId: '', source: null, ports: received.ports, target: worker, currentTarget: worker });
    } else if (kind === 'messageerror') {
      fire(worker, { type: 'messageerror', data: null, origin: '', lastEventId: '', source: null, ports: [], target: worker, currentTarget: worker });
    } else if (kind === 'error') {
      var event = { type: 'error', message: message, filename: filename, lineno: line, colno: column, error: null,
        target: worker, currentTarget: worker, cancelable: true, defaultPrevented: false,
        preventDefault: function () { this.defaultPrevented = true; } };
      fire(worker, event);
      if (!event.defaultPrevented) console.error('Uncaught (in worker) ' + message);
    }
  }
  __chuzzWorkerRegisterPump(deliver);
  g.Worker = Worker;
})(globalThis);"#;

/// Install `Worker` on a page realm. The page's network provider serves the worker scripts.
pub(super) fn install_page(
    document: &mut EkojitDocument,
    net: Arc<NetProvider>,
    page_wake: crate::net_bridge::PageWake,
) -> Result<(), String> {
    let state = Rc::new(PageWorkers {
        cache: Arc::default(),
        net,
        inbox: Arc::new(PageInbox {
            events: Mutex::new(VecDeque::new()),
            waker: Mutex::new(None),
            page_wake,
        }),
        lifetime: Arc::clone(&document.inner().teardown),
        workers: RefCell::new(HashMap::new()),
        next_id: Cell::new(1),
        pump: RefCell::new(None),
    });
    document
        .with_realm_host(|realm| {
            realm.set_state(PAGE_KEY, state)?;
            realm.register_intrinsic("__chuzzWorkerCreate", 3, page_create)?;
            realm.register_raw_intrinsic("__chuzzWorkerPost", 3, page_post)?;
            realm.register_intrinsic("__chuzzWorkerTerminate", 1, page_terminate)?;
            realm.register_intrinsic("__chuzzWorkerRegisterPump", 1, page_register_pump)?;
            Ok(())
        })
        .map_err(|error| format!("worker installation failed: {error:?}"))?;
    document
        .eval_source(Arc::new(PageSource {
            text: Arc::from(PAGE_SOURCE),
            url: Arc::from("chuzz:webapi-worker"),
        }))
        .map(|_| ())
        .map_err(|error| format!("worker installation failed: {error}"))
}

fn page_state(realm: &RealmHost<'_>) -> Result<Rc<PageWorkers>, NativeFailure> {
    realm
        .state(PAGE_KEY)
        .ok_or_else(|| refused("page worker state is unavailable"))
}

fn page_create(realm: &mut RealmHost<'_>, args: &[HostValue]) -> Result<HostValue, NativeFailure> {
    let state = page_state(realm)?;
    let href = args.first().map(text_of).unwrap_or_default();
    let url = Url::parse(&href).map_err(|_| refused("invalid worker URL"))?;
    let module = args.get(1).map(text_of).as_deref() == Some("module");
    let name = args.get(2).map(text_of).unwrap_or_default();
    let active = state
        .workers
        .borrow()
        .values()
        .filter(|worker| !worker.signal.terminated())
        .count();
    if active >= MAX_WORKERS {
        return Err(refused("worker limit"));
    }
    let id = state.next_id.get();
    let signal = Arc::new(WorkerSignal::default());
    let task = start_worker(WorkerStart {
        id,
        url,
        module,
        name,
        cache: Arc::clone(&state.cache),
        net: Arc::clone(&state.net),
        page: Arc::clone(&state.inbox),
        signal: Arc::clone(&signal),
        page_lease: state.lifetime.lease(),
    })?;
    state.next_id.set(id + 1);
    state.workers.borrow_mut().insert(
        id,
        PageWorker {
            signal,
            _task: task,
        },
    );
    Ok(HostValue::Number(id as f64))
}

fn page_post(realm: &mut RealmHost<'_>, _: &[HostValue]) -> Result<HostValue, NativeFailure> {
    let state = page_state(realm)?;
    let HostValue::Number(id) = realm.raw_argument(0)? else {
        return Err(refused("worker id required"));
    };
    let message = match realm.serialize_raw_message(1, Some(2)) {
        Ok(message) => message,
        Err(NativeFailure::Refused(code)) if code.contains("DATA_CLONE") => {
            return Ok(utf16("The object could not be cloned."));
        }
        Err(failure) => return Err(failure),
    };
    // A terminated worker drops messages silently (the message is still serialized: transfers detach).
    if let Some(worker) = state.workers.borrow().get(&(id as u64)) {
        worker.signal.post(message);
    }
    Ok(HostValue::Boolean(true))
}

fn page_terminate(
    realm: &mut RealmHost<'_>,
    args: &[HostValue],
) -> Result<HostValue, NativeFailure> {
    let state = page_state(realm)?;
    if let Some(HostValue::Number(id)) = args.first() {
        drop(state.workers.borrow_mut().remove(&(*id as u64)));
    }
    Ok(HostValue::Undefined)
}

fn page_register_pump(
    realm: &mut RealmHost<'_>,
    args: &[HostValue],
) -> Result<HostValue, NativeFailure> {
    let state = page_state(realm)?;
    let callback = realm.retain_callback(args.first().ok_or_else(|| refused("pump required"))?)?;
    *state.pump.borrow_mut() = Some(callback);
    Ok(HostValue::Undefined)
}

/// Page realm poll: remember the waker and deliver queued worker events. Returns whether any ran.
pub(super) fn poll_page(
    realm: &mut RealmHost<'_>,
    waker: Option<&Waker>,
) -> Result<bool, NativeFailure> {
    let Some(state) = realm.state::<PageWorkers>(PAGE_KEY) else {
        return Ok(false);
    };
    if let Some(waker) = waker
        && let Ok(mut slot) = state.inbox.waker.lock()
        && !slot.as_ref().is_some_and(|old| old.will_wake(waker))
    {
        *slot = Some(waker.clone());
    }
    let Some(pump) = state.pump.borrow().clone() else {
        return Ok(false);
    };
    let mut delivered = 0;
    while delivered < MAX_EVENTS_PER_POLL {
        let next = state
            .inbox
            .events
            .lock()
            .ok()
            .and_then(|mut events| events.pop_front());
        let Some((id, event)) = next else { break };
        delivered += 1;
        let live = state.workers.borrow().contains_key(&id);
        let args = match event {
            ToPage::Console { level, message } => {
                vec![
                    HostValue::Number(id as f64),
                    utf16("console"),
                    utf16(&message),
                    utf16(&level),
                ]
            }
            _ if !live => continue,
            ToPage::Closed => {
                drop(state.workers.borrow_mut().remove(&id));
                vec![HostValue::Number(id as f64), utf16("closed")]
            }
            ToPage::Message(message) => match realm.deserialize_message(message) {
                Ok(data) => vec![HostValue::Number(id as f64), utf16("message"), data],
                Err(_) => vec![HostValue::Number(id as f64), utf16("messageerror")],
            },
            ToPage::Error {
                message,
                filename,
                line,
                column,
            } => vec![
                HostValue::Number(id as f64),
                utf16("error"),
                HostValue::Null,
                utf16(&message),
                utf16(&filename),
                HostValue::Number(f64::from(line)),
                HostValue::Number(f64::from(column)),
            ],
        };
        realm.dispatch_callback(&pump, &args)?;
    }
    if delivered == MAX_EVENTS_PER_POLL
        && state
            .inbox
            .events
            .lock()
            .is_ok_and(|events| !events.is_empty())
        && let Some(waker) = state.inbox.waker.lock().ok().and_then(|slot| slot.clone())
    {
        waker.wake();
    }
    Ok(delivered > 0)
}

// ---------------------------------------------------------------------------------------------
// Worker side

struct WorkerStart {
    cache: Arc<WorkerScriptCache>,
    id: u64,
    url: Url,
    module: bool,
    name: String,
    net: Arc<NetProvider>,
    page: Arc<PageInbox>,
    signal: Arc<WorkerSignal>,
    page_lease: ReleaseLease,
}

struct WorkerCleanup {
    document: Option<Box<EkojitDocument>>,
    page: Arc<PageInbox>,
    signal: Arc<WorkerSignal>,
    id: u64,
    page_lease: Option<ReleaseLease>,
}

impl Drop for WorkerCleanup {
    fn drop(&mut self) {
        let notify_page = self.signal.terminate();
        if let Some(document) = self.document.take() {
            let receipt = document.dispose();
            if !receipt.complete() {
                // Only the receipt and lease travel to the shared executor.
                let page_lease = self.page_lease.take();
                drop(nagoya::spawn(async move {
                    receipt.released().await;
                    drop(page_lease);
                }));
            }
        }
        if notify_page {
            self.page.push(self.id, ToPage::Closed);
        }
    }
}

struct WorkerScope {
    id: u64,
    url: Url,
    net: Arc<NetProvider>,
    page: Arc<PageInbox>,
    closing: Cell<bool>,
    started: Instant,
    pump: RefCell<Option<HostHandle>>,
}

const SCOPE_SOURCE: &str = r#"(function (g, href, name, classic) {
  'use strict';
  var post = __chuzzWorkerScopePost, close = __chuzzWorkerScopeClose, load = __chuzzWorkerImport, now = __chuzzWorkerNow;
  var listeners = Object.create(null);
  function domError(name, message) {
    if (typeof DOMException === 'function') return new DOMException(message, name);
    var error = new Error(message); error.name = name; return error;
  }
  // MessagePorts in a transfer list travel as ids beside the message: the
  // sender releases them, the receiver adopts them and gets fresh port objects.
  var PortMessage = '__chuzzWorkerPorts';
  function platform(op) {
    var result = JSON.parse(__chuzzPlatformCall(JSON.stringify(op)));
    if (result && result.error) { var error = new Error(result.error); error.name = 'DataCloneError'; throw error; }
    return result && result.value;
  }
  function splitTransfer(list) {
    var moved = [], rest = [];
    (list || []).forEach(function (item) {
      if (typeof g.MessagePort === 'function' && item instanceof g.MessagePort) {
        if (item._closed) throw domError('DataCloneError', 'Only open MessagePorts can be transferred');
        if (moved.indexOf(item) !== -1) throw domError('DataCloneError', 'A port appears twice in the transfer list');
        moved.push(item);
      } else rest.push(item);
    });
    return { moved: moved, rest: rest };
  }
  function sendWithPorts(send, message, list) {
    var split = splitTransfer(list);
    if (!split.moved.length) return send(message, list);
    var ids = split.moved.map(function (port) { return port._id; });
    platform({ op: 'port-release', ports: ids });
    var envelope = {}; envelope[PortMessage] = ids; envelope.data = message;
    var outcome = send(envelope, split.rest);
    if (outcome !== true) { platform({ op: 'port-adopt', ports: ids }); return outcome; }
    split.moved.forEach(function (port) { port._closed = true; });
    return true;
  }
  function receivePorts(data) {
    if (!data || typeof data !== 'object' || !Array.isArray(data[PortMessage])) return { data: data, ports: [] };
    var ids = data[PortMessage].filter(function (id) { return typeof id === 'number'; });
    platform({ op: 'port-adopt', ports: ids });
    var Port = g.MessagePort;
    return { data: data.data, ports: typeof Port === 'function' ? ids.map(function (id) { return new Port(id); }) : [] };
  }
  function listen(target, type, callback) {
    if (typeof callback !== 'function' && !(callback && typeof callback.handleEvent === 'function')) return;
    var list = target._listeners[type] || (target._listeners[type] = []);
    if (list.indexOf(callback) < 0) list.push(callback);
  }
  function fire(target, event) {
    var handler = target['on' + event.type], list = (target._listeners[event.type] || []).slice();
    if (typeof handler === 'function') list.unshift(handler);
    list.forEach(function (callback) {
      try { if (typeof callback === 'function') callback.call(target, event); else callback.handleEvent(event); }
      catch (error) { Promise.resolve().then(function () { throw error; }); }
    });
  }
  var scope = {
    get onmessage() { return onmessage; },
    set onmessage(handler) { onmessage = handler; },
    get onmessageerror() { return onmessageerror; },
    set onmessageerror(handler) { onmessageerror = handler; },
    get onerror() { return onerror; },
    set onerror(handler) { onerror = handler; }
  };
  var location = new URL(href);
  function listen(type, callback) {
    if (typeof callback !== 'function' && !(callback && typeof callback.handleEvent === 'function')) return;
    var list = listeners[type] || (listeners[type] = []);
    if (list.indexOf(callback) < 0) list.push(callback);
  }
  function fire(event) {
    var handler = scope['on' + event.type], list = (listeners[event.type] || []).slice();
    if (typeof handler === 'function') list.unshift(handler);
    var failure = null;
    list.forEach(function (callback) {
      try { if (typeof callback === 'function') callback.call(scope, event); else callback.handleEvent(event); }
      catch (error) { if (failure === null) failure = error; }
    });
    if (failure !== null) throw failure;
  }
  scope.postMessage = function (message, transfer) {
    var list = transfer;
    if (list !== undefined && list !== null && !Array.isArray(list)) {
      if (typeof list === 'object' && !(Symbol.iterator in list)) list = list.transfer;
      if (list !== undefined && list !== null) list = Array.from(list);
    }
    var outcome = sendWithPorts(function (data, rest) { return post(data, rest === undefined ? null : rest); }, message, list);
    if (outcome !== true) {
      var error = typeof DOMException === 'function' ? new DOMException(outcome, 'DataCloneError') : new Error(outcome);
      if (!(error instanceof Error) || error.name !== 'DataCloneError') error.name = 'DataCloneError';
      throw error;
    }
  };
  scope.close = function () { close(); };
  scope.addEventListener = function (type, callback) { listen(String(type), callback); };
  scope.removeEventListener = function (type, callback) {
    var list = listeners[String(type)]; if (!list) return;
    var index = list.indexOf(callback); if (index >= 0) list.splice(index, 1);
  };
  scope.dispatchEvent = function (event) { fire(event); return !event.defaultPrevented; };
  scope.name = name;
  scope.location = { href: location.href, origin: location.origin, protocol: location.protocol, host: location.host,
    hostname: location.hostname, port: location.port, pathname: location.pathname, search: location.search,
    hash: location.hash, toString: function () { return location.href; } };
  scope.navigator = (function () {
    var env = typeof __chuzzBrowserEnvironment === 'function' ? __chuzzBrowserEnvironment() : (g.navigator || {});
    var meta = env.__chuzzUaHints;
    var wnav = {
      userAgent: env.userAgent || '',
      appVersion: env.appVersion || '',
      appCodeName: 'Mozilla',
      appName: 'Netscape',
      product: 'Gecko',
      vendor: env.vendor === undefined ? '' : env.vendor,
      platform: env.platform || '',
      language: env.language || 'en-US',
      languages: Array.isArray(env.languages) ? env.languages.slice() : ['en-US', 'en'],
      hardwareConcurrency: env.hardwareConcurrency || 1,
      onLine: true,
      webdriver: false
    };
    if (typeof Object.freeze === 'function') Object.freeze(wnav.languages);
    if (meta) {
      wnav.userAgentData = {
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
    if (g.navigator && g.navigator.locks) wnav.locks = g.navigator.locks;
    return wnav;
  })();
  var origin = now();
  scope.performance = { timeOrigin: origin, now: function () { return now() - origin; } };
  if (classic) {
    scope.importScripts = function () {
      for (var i = 0; i < arguments.length; i++) {
        var raw = String(arguments[i]);
        var url = /^data:/i.test(raw) ? raw : new URL(raw, location.href).href;
        var source = load(url);
        if (typeof source !== 'string') {
          var error = typeof DOMException === 'function' ? new DOMException("Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '" + url + "' failed to load.", 'NetworkError') : new Error('importScripts failed: ' + url);
          throw error;
        }
        var label = /^data:/i.test(url) ? 'data:importScripts' : url;
        (0, eval)(source + '\n//# sourceURL=' + label);
      }
    };
  }
  // The scope is the worker's globalThis, so it carries every global a worker
  // has: the ECMAScript built-ins (libraries find the global object by
  // checking `globalThis.Math === Math`) and the worker web APIs.
  ['Object', 'Function', 'Array', 'Number', 'String', 'Boolean', 'Symbol', 'BigInt', 'Math', 'JSON', 'Reflect',
   'Proxy', 'Date', 'RegExp', 'Error', 'EvalError', 'RangeError', 'ReferenceError', 'SyntaxError', 'TypeError',
   'URIError', 'AggregateError', 'Promise', 'Map', 'Set', 'WeakMap', 'WeakSet', 'WeakRef', 'FinalizationRegistry',
   'ArrayBuffer', 'SharedArrayBuffer', 'DataView', 'Atomics', 'Int8Array', 'Uint8Array', 'Uint8ClampedArray',
   'Int16Array', 'Uint16Array', 'Int32Array', 'Uint32Array', 'Float32Array', 'Float64Array', 'BigInt64Array',
   'BigUint64Array', 'Intl', 'WebAssembly', 'NaN', 'Infinity', 'undefined', 'eval', 'isFinite', 'isNaN',
   'parseFloat', 'parseInt', 'encodeURI', 'encodeURIComponent', 'decodeURI', 'decodeURIComponent', 'escape',
   'unescape',
   'setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'queueMicrotask', 'structuredClone', 'console',
   'URL', 'URLSearchParams', 'TextEncoder', 'TextDecoder', 'crypto', 'Crypto', 'SubtleCrypto', 'CryptoKey',
   'atob', 'btoa', 'fetch', 'XMLHttpRequest', 'AbortController', 'AbortSignal', 'Event', 'EventTarget', 'MessageEvent',
   'ErrorEvent', 'CustomEvent', 'DOMException', 'Blob', 'File', 'FileReader', 'FormData', 'Response', 'Request',
   'Headers', 'MessageChannel', 'MessagePort', 'BroadcastChannel', 'ReadableStream', 'WritableStream',
   'TransformStream', 'CompressionStream', 'DecompressionStream', 'TextEncoderStream', 'TextDecoderStream',
   'indexedDB', 'IDBKeyRange', 'caches', 'locks', 'WebSocket', 'ImageData', 'OffscreenCanvas'
  ].forEach(function (key) {
    try { var value = g[key]; if (value !== undefined && !(key in scope)) scope[key] = value; } catch (_) {}
  });
  return scope;
})"#;

const MESSAGE_PUMP: &str = r#"(function (scope, report) {
  var g = globalThis;
  function domError(name, message) {
    if (typeof DOMException === 'function') return new DOMException(message, name);
    var error = new Error(message); error.name = name; return error;
  }
  // MessagePorts in a transfer list travel as ids beside the message: the
  // sender releases them, the receiver adopts them and gets fresh port objects.
  var PortMessage = '__chuzzWorkerPorts';
  function platform(op) {
    var result = JSON.parse(__chuzzPlatformCall(JSON.stringify(op)));
    if (result && result.error) { var error = new Error(result.error); error.name = 'DataCloneError'; throw error; }
    return result && result.value;
  }
  function splitTransfer(list) {
    var moved = [], rest = [];
    (list || []).forEach(function (item) {
      if (typeof g.MessagePort === 'function' && item instanceof g.MessagePort) {
        if (item._closed) throw domError('DataCloneError', 'Only open MessagePorts can be transferred');
        if (moved.indexOf(item) !== -1) throw domError('DataCloneError', 'A port appears twice in the transfer list');
        moved.push(item);
      } else rest.push(item);
    });
    return { moved: moved, rest: rest };
  }
  function sendWithPorts(send, message, list) {
    var split = splitTransfer(list);
    if (!split.moved.length) return send(message, list);
    var ids = split.moved.map(function (port) { return port._id; });
    platform({ op: 'port-release', ports: ids });
    var envelope = {}; envelope[PortMessage] = ids; envelope.data = message;
    var outcome = send(envelope, split.rest);
    if (outcome !== true) { platform({ op: 'port-adopt', ports: ids }); return outcome; }
    split.moved.forEach(function (port) { port._closed = true; });
    return true;
  }
  function receivePorts(data) {
    if (!data || typeof data !== 'object' || !Array.isArray(data[PortMessage])) return { data: data, ports: [] };
    var ids = data[PortMessage].filter(function (id) { return typeof id === 'number'; });
    platform({ op: 'port-adopt', ports: ids });
    var Port = g.MessagePort;
    return { data: data.data, ports: typeof Port === 'function' ? ids.map(function (id) { return new Port(id); }) : [] };
  }
  function listen(target, type, callback) {
    if (typeof callback !== 'function' && !(callback && typeof callback.handleEvent === 'function')) return;
    var list = target._listeners[type] || (target._listeners[type] = []);
    if (list.indexOf(callback) < 0) list.push(callback);
  }
  function fire(target, event) {
    var handler = target['on' + event.type], list = (target._listeners[event.type] || []).slice();
    if (typeof handler === 'function') list.unshift(handler);
    list.forEach(function (callback) {
      try { if (typeof callback === 'function') callback.call(target, event); else callback.handleEvent(event); }
      catch (error) { Promise.resolve().then(function () { throw error; }); }
    });
  }
  return function (kind, data) {
    var received = kind === 'message' ? receivePorts(data) : { data: null, ports: [] };
    var event = { type: kind, data: received.data, origin: '', lastEventId: '', source: null, ports: received.ports,
      target: scope, currentTarget: scope };
    try { scope.dispatchEvent(event); }
    catch (error) {
      // Report the exception: an ErrorEvent at the worker global scope, then (not canceled) at the Worker.
      var message = 'Uncaught ' + (error instanceof Error ? error.name + ': ' + error.message : String(error));
      var failure = { type: 'error', message: message, filename: '', lineno: 0, colno: 0, error: error, cancelable: true,
        defaultPrevented: false, preventDefault: function () { this.defaultPrevented = true; }, target: scope, currentTarget: scope };
      try { scope.dispatchEvent(failure); } catch (_) {}
      if (!failure.defaultPrevented) report(message);
    }
  };
})"#;

fn scope_state(realm: &RealmHost<'_>) -> Result<Rc<WorkerScope>, NativeFailure> {
    realm
        .state(SCOPE_KEY)
        .ok_or_else(|| refused("worker scope state is unavailable"))
}

fn scope_post(realm: &mut RealmHost<'_>, _: &[HostValue]) -> Result<HostValue, NativeFailure> {
    let scope = scope_state(realm)?;
    let message = match realm.serialize_raw_message(0, Some(1)) {
        Ok(message) => message,
        Err(NativeFailure::Refused(code)) if code.contains("DATA_CLONE") => {
            return Ok(utf16("The object could not be cloned."));
        }
        Err(failure) => return Err(failure),
    };
    if !scope.closing.get() {
        scope.page.push(scope.id, ToPage::Message(message));
    }
    Ok(HostValue::Boolean(true))
}

fn scope_close(realm: &mut RealmHost<'_>, _: &[HostValue]) -> Result<HostValue, NativeFailure> {
    scope_state(realm)?.closing.set(true);
    Ok(HostValue::Undefined)
}

fn scope_now(realm: &mut RealmHost<'_>, _: &[HostValue]) -> Result<HostValue, NativeFailure> {
    let scope = scope_state(realm)?;
    Ok(HostValue::Number(
        scope.started.elapsed().as_secs_f64() * 1000.0,
    ))
}

fn scope_register_pump(
    realm: &mut RealmHost<'_>,
    args: &[HostValue],
) -> Result<HostValue, NativeFailure> {
    let scope = scope_state(realm)?;
    let callback = realm.retain_callback(args.first().ok_or_else(|| refused("pump required"))?)?;
    *scope.pump.borrow_mut() = Some(callback);
    Ok(HostValue::Undefined)
}

fn scope_error(realm: &mut RealmHost<'_>, args: &[HostValue]) -> Result<HostValue, NativeFailure> {
    let scope = scope_state(realm)?;
    let message = bounded(&args.first().map(text_of).unwrap_or_default());
    scope.page.push(
        scope.id,
        ToPage::Error {
            message,
            filename: scope.url.to_string(),
            line: 0,
            column: 0,
        },
    );
    Ok(HostValue::Undefined)
}

fn scope_import(realm: &mut RealmHost<'_>, args: &[HostValue]) -> Result<HostValue, NativeFailure> {
    let scope = scope_state(realm)?;
    let href = args.first().map(text_of).unwrap_or_default();
    let Ok(url) = Url::parse(&href) else {
        return Ok(HostValue::Null);
    };
    // importScripts runs synchronously in the guest activation. Until Ekojit
    // can suspend and resume the intrinsic, the fetch can block this lane.
    Ok(nagoya::block_on(fetch_text(&scope.net, &url)).map_or(HostValue::Null, |text| utf16(&text)))
}

async fn fetch_text(net: &NetProvider, url: &Url) -> Result<String, String> {
    let mut request = Request::get(url.clone());
    let initiator = net.initiator().document_url().cloned();
    crate::identity::stamp_request_headers(
        &mut request.headers,
        net.user_agent(),
        &request.url.clone(),
        crate::identity::RequestKind::Subresource {
            destination: "script",
            initiator: initiator.as_ref(),
        },
    );
    match nagoya::timeout(SCRIPT_DEADLINE, net.fetch_async(request)).await {
        Ok(Ok((_, bytes))) => Ok(crate::decode::decode_owned_body(bytes)),
        Ok(Err(error)) => Err(format!("{error:?}")),
        Err(_) => Err(String::from("timed out")),
    }
}

async fn run_worker(start: WorkerStart) {
    let WorkerStart {
        id,
        url,
        module,
        name,
        cache,
        net,
        page,
        signal,
        page_lease,
    } = start;
    let mut cleanup = WorkerCleanup {
        document: None,
        page: Arc::clone(&page),
        signal: Arc::clone(&signal),
        id,
        page_lease: Some(page_lease),
    };
    let report = |message: String| {
        page.push(
            id,
            ToPage::Error {
                message,
                filename: url.to_string(),
                line: 0,
                column: 0,
            },
        );
    };
    let html = if module {
        format!(
            "<!doctype html><script type=\"module\" src=\"{}\"></script>",
            url.as_str().replace('"', "%22")
        )
    } else {
        String::from("<!doctype html>")
    };
    let lifetime = Teardown::new();
    let abort = blitz_traits::net::AbortSignal::default();
    let config = DocumentConfig {
        base_url: Some(url.to_string()),
        teardown: Some(Arc::clone(&lifetime)),
        abort_signal: Some(abort.clone()),
        ..Default::default()
    };
    let document = match EkojitDocument::from_html(Arc::from(html), config, NativePageDefect::None)
    {
        Ok(document) => cleanup.document.insert(Box::new(document)).as_mut(),
        Err(error) => return report(format!("worker realm failed to start: {error}")),
    };
    let _ = document.set_initial_script_budget(Duration::from_secs(if cfg!(debug_assertions) {
        60
    } else {
        30
    }));
    let network = crate::script_host::HostInstallContext {
        net: Arc::clone(&net),
        // Resolve ordinary relative requests from the worker script while
        // retaining the creator provider and its network policy. Data URL
        // workers keep the existing creator base for their network host.
        base: if matches!(url.scheme(), "http" | "https") {
            Some(url.clone())
        } else {
            net.initiator().document_url().cloned()
        },
        deadline: crate::net_bridge::WORKER_FETCH_DEADLINE,
        wake: crate::net_bridge::PageWake::default(),
        lifetime,
        signal: abort,
        frame: None,
        session_backing: None,
    };
    if let Err(error) =
        crate::page_ekojit_bridge::install_worker_network(document, network, url.as_str()).await
    {
        return report(format!("worker network failed to start: {error}"));
    }
    let scope = Rc::new(WorkerScope {
        id,
        url: url.clone(),
        net: Arc::clone(&net),
        page: Arc::clone(&page),
        closing: Cell::new(false),
        started: Instant::now(),
        pump: RefCell::new(None),
    });
    let installed = document.with_realm_host(|realm| {
        realm.set_state(SCOPE_KEY, Rc::clone(&scope))?;
        realm.register_raw_intrinsic("__chuzzWorkerScopePost", 2, scope_post)?;
        realm.register_intrinsic("__chuzzWorkerScopeClose", 0, scope_close)?;
        realm.register_intrinsic("__chuzzWorkerImport", 1, scope_import)?;
        realm.register_intrinsic("__chuzzWorkerNow", 0, scope_now)?;
        realm.register_intrinsic("__chuzzWorkerRegisterPump", 1, scope_register_pump)?;
        realm.register_intrinsic("__chuzzWorkerScopeError", 1, scope_error)?;
        Ok(())
    });
    if let Err(error) = installed {
        return report(format!("worker realm failed to start: {error:?}"));
    }
    // The worker global scope replaces the document globals: self and globalThis are the scope,
    // and a worker has no document or window.
    let quoted = |text: &str| serde_json::to_string(text).unwrap_or_else(|_| String::from("\"\""));
    let bootstrap = format!(
        "var onmessage = null, onmessageerror = null, onerror = null;\n\
         var __chuzzScope = {SCOPE_SOURCE}(globalThis, {}, {}, {});\n\
         __chuzzWorkerRegisterPump({MESSAGE_PUMP}(__chuzzScope, __chuzzWorkerScopeError));\n\
         globalThis.__chuzzWorkerScopeInstall = __chuzzScope;",
        quoted(url.as_str()),
        quoted(&name),
        !module
    );
    if let Err(error) = document
        .eval_source_async(Arc::new(PageSource {
            text: Arc::from(bootstrap),
            url: Arc::from("chuzz:worker-scope"),
        }))
        .await
    {
        return report(format!("worker scope failed to start: {error}"));
    }
    let scoped = document.with_realm_host(|realm| {
        realm.install_global_scope(
            "__chuzzWorkerScopeInstall",
            &[
                "postMessage",
                "close",
                "addEventListener",
                "removeEventListener",
                "dispatchEvent",
                "name",
                "location",
                "navigator",
                "performance",
            ],
            &["document", "window", "__chuzzWorkerScopeInstall"],
        )?;
        if !module {
            realm.install_global_scope("__chuzzScope", &["importScripts"], &[])?;
        }
        Ok(())
    });
    if let Err(error) = scoped {
        return report(format!("worker scope failed to start: {error:?}"));
    }
    let mut error_cursor = document
        .runtime_errors()
        .last()
        .map_or(0, |entry| entry.sequence);
    let mut console_cursor = document
        .console_entries()
        .last()
        .map_or(0, |entry| entry.sequence);
    if signal.terminated() {
        return;
    }
    // Keep startup in this local task. Dropping it cancels pending compilation
    // and fetches before WorkerCleanup disposes the owner document.
    if module {
        document.set_script_fetcher(WorkerModuleScripts { cache, net });
        if let Err(error) = document.execute_scripts_async().await {
            report(format!("{error}"));
        }
    } else {
        let source = cache.load(&net, &url).await;
        if signal.terminated() {
            return;
        }
        match source {
            Ok(text) => {
                let source_url = if url.scheme() == "data" {
                    "data:worker"
                } else {
                    url.as_str()
                };
                if let Err(error) = document
                    .eval_source_async(Arc::new(PageSource {
                        text,
                        url: Arc::from(source_url),
                    }))
                    .await
                {
                    report(format!("{error}"));
                    error_cursor = document
                        .runtime_errors()
                        .last()
                        .map_or(error_cursor, |entry| entry.sequence);
                }
            }
            Err(error) => {
                // A failed worker script fetch fires a plain error event at the Worker object.
                report(format!("Failed to load worker script {url}: {error}"));
                return;
            }
        }
    }
    forward_diagnostics(
        document,
        &page,
        id,
        &url,
        &mut error_cursor,
        &mut console_cursor,
    );
    poll_fn(|cx| {
        if scope.closing.get() {
            return Poll::Ready(());
        }
        let Some((message, more_messages)) =
            signal.begin_turn(cx.waker(), !document.has_pending_jobs())
        else {
            return Poll::Ready(());
        };
        // Keep the next message queued until the previous turn's checkpoint drains.
        let pump = scope.pump.borrow().clone();
        if let (Some(message), Some(pump)) = (message, pump) {
            let delivered = document.with_realm_host(|realm| {
                let args = match realm.deserialize_message(message) {
                    Ok(data) => [utf16("message"), data],
                    Err(_) => [utf16("messageerror"), HostValue::Null],
                };
                realm.dispatch_callback(&pump, &args).map(|_| ())
            });
            if let Err(failure) = delivered {
                document.report_runtime_error(format!("{failure:?}"));
            }
            forward_diagnostics(
                document,
                &page,
                id,
                &url,
                &mut error_cursor,
                &mut console_cursor,
            );
        }
        if signal.terminated() {
            return Poll::Ready(());
        }

        // Blitz binds PageWake through the host poll and arms its Nagoya timer
        // with this context. It also wakes the task when microtasks remain.
        document.poll_for_settle(Some(Context::from_waker(cx.waker())), !scope.closing.get());
        forward_diagnostics(
            document,
            &page,
            id,
            &url,
            &mut error_cursor,
            &mut console_cursor,
        );
        if scope.closing.get() {
            return Poll::Ready(());
        }
        if more_messages && !document.has_pending_jobs() {
            cx.waker().wake_by_ref();
        }
        Poll::Pending
    })
    .await;
}

/// Console and error strings cross to the page as converted data, which has a byte quota: cap them.
const MAX_FORWARDED_TEXT: usize = 16 * 1024;

fn bounded(text: &str) -> String {
    if text.len() <= MAX_FORWARDED_TEXT {
        return text.to_owned();
    }
    let mut end = MAX_FORWARDED_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}... [{} bytes truncated]", &text[..end], text.len() - end)
}

fn forward_diagnostics(
    document: &EkojitDocument,
    page: &PageInbox,
    id: u64,
    url: &Url,
    error_cursor: &mut u64,
    console_cursor: &mut u64,
) {
    for entry in document.console_entries() {
        if entry.sequence > *console_cursor {
            *console_cursor = entry.sequence;
            page.push(
                id,
                ToPage::Console {
                    level: entry.level.clone(),
                    message: bounded(&entry.message),
                },
            );
        }
    }
    for entry in document.runtime_errors() {
        if entry.sequence > *error_cursor {
            *error_cursor = entry.sequence;
            page.push(
                id,
                ToPage::Error {
                    message: bounded(&entry.message),
                    filename: url.to_string(),
                    line: 0,
                    column: 0,
                },
            );
        }
    }
}
