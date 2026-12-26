//! Concrete public page runtime adapter backed by `ps-blitz-script::native::Guest`
//! and (when the `boa` feature is enabled) `ps-boa-engine`.
//!
//! This driver requires no private registry crates (`crates.vip` / `ekojit`) and
//! preserves the same `PageRuntimeDriver` and `izumo::DocumentHost` contracts.

use std::cell::{Ref, RefCell, RefMut};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Waker};

#[cfg(feature = "gui")]
use std::any::Any;
#[cfg(feature = "gui")]
use std::sync::OnceLock;

use blitz_dom::{BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, NodeId};
use blitz_script::native::{
    Error as GuestError, Guest, GuestHost, HostJob, NativeStorageBridge, Result as GuestResult,
    RuntimeBridge, Value as GuestValue,
};
use blitz_script::{
    BoundScriptDocument, DiagnosticBatch, DiagnosticEntry, DiagnosticStreamBatch,
    ScriptDocumentBackend,
};
use blitz_traits::events::{BlitzPointerEvent, DomEvent, UiEvent};
#[cfg(feature = "gui")]
use url::Url;

use crate::page_document::{PageDiagnosticBatch, PageRuntimeDriver};
use crate::page_public_workers::{PageWorker, WorkerRealm, WorkerShared};
use crate::page_script_host::ChuzzPageRuntimeHost;
use crate::script_host::{HostError, HostFrame, HostFrameSource, HostValue};

type PublicScriptDocument =
    BoundScriptDocument<Guest<PublicPageBridge>, GuestHost<PublicPageBridge>>;

#[cfg(feature = "gui")]
const IZUMO_IPC_SHIM: &str = r#"
(function (global) {
  "use strict";
  if (global.__IZUMO__) return;
  var pending = new Map();
  var listeners = new Map();
  var nextRequestId = 1;
  var nextListenerId = 1;

  function invoke(cmd, args) {
    if (typeof cmd !== "string" || cmd.trim().length === 0) {
      return Promise.reject(new TypeError("izumo command must be nonempty"));
    }
    var id = nextRequestId++;
    return new Promise(function (resolve, reject) {
      pending.set(id, { resolve: resolve, reject: reject });
      try {
        global.ipc.postMessage(JSON.stringify({
          cmd: cmd,
          id: id,
          args: args === undefined ? {} : args
        }));
      } catch (error) {
        pending.delete(id);
        reject(error);
      }
    });
  }

  function listen(event, callback) {
    if (typeof event !== "string" || event.trim().length === 0) {
      return Promise.reject(new TypeError("izumo event must be nonempty"));
    }
    if (typeof callback !== "function") {
      return Promise.reject(new TypeError("izumo listener must be a function"));
    }
    var id = nextListenerId++;
    var callbacks = listeners.get(event);
    if (!callbacks) {
      callbacks = new Map();
      listeners.set(event, callbacks);
    }
    callbacks.set(id, callback);
    var active = true;
    return Promise.resolve(function () {
      if (!active) return;
      active = false;
      callbacks.delete(id);
      if (callbacks.size === 0) listeners.delete(event);
    });
  }

  function reply(id, success, payload) {
    var request = pending.get(id);
    if (!request) return;
    pending.delete(id);
    if (success) request.resolve(payload);
    else request.reject(payload);
  }

  function emit(event, payload) {
    var callbacks = listeners.get(event);
    if (!callbacks) return;
    var entries = Array.from(callbacks.entries());
    for (var i = 0; i < entries.length; i++) {
      var id = entries[i][0];
      var callback = entries[i][1];
      if (!callbacks.has(id)) continue;
      try {
        callback({ event: event, id: id, payload: payload });
      } catch (error) {
        if (global.console && typeof global.console.error === "function") {
          global.console.error("izumo event listener failed", error);
        }
      }
    }
  }

  global.__IZUMO__ = Object.freeze({ invoke: invoke, listen: listen, _reply: reply, _emit: emit });
})(globalThis);
"#;

#[cfg(feature = "boa")]
struct BoaEvaluator {
    context: boa_engine::Context,
}

#[cfg(feature = "boa")]
impl BoaEvaluator {
    fn new() -> Self {
        let mut context = boa_engine::Context::default();
        let limits = context.runtime_limits_mut();
        limits.set_loop_iteration_limit(1_000_000);
        limits.set_recursion_limit(512);
        limits.set_host_recursion_limit(128);
        Self { context }
    }

    fn eval_json(&mut self, source: &str) -> Result<serde_json::Value, String> {
        let value = self
            .context
            .eval(boa_engine::Source::from_bytes(source.as_bytes()))
            .map_err(|error| error.to_string())?;
        if value.is_undefined() {
            return Ok(serde_json::Value::Null);
        }
        value
            .to_json(&mut self.context)
            .map(|json| json.unwrap_or(serde_json::Value::Null))
            .map_err(|error| error.to_string())
    }

    fn eval_guest_value(&mut self, source: &str) -> GuestResult<GuestValue> {
        let value = self
            .context
            .eval(boa_engine::Source::from_bytes(source.as_bytes()))
            .map_err(|error| GuestError::new("Error", error.to_string()))?;
        if value.is_undefined() {
            return Ok(GuestValue::Undefined);
        }
        let json = value
            .to_json(&mut self.context)
            .map_err(|error| GuestError::new("TypeError", error.to_string()))?
            .unwrap_or(serde_json::Value::Null);
        Ok(json_to_guest_value(&json))
    }
}

#[cfg(feature = "boa")]
fn json_to_guest_value(value: &serde_json::Value) -> GuestValue {
    match value {
        serde_json::Value::Null => GuestValue::Null,
        serde_json::Value::Bool(flag) => GuestValue::Bool(*flag),
        serde_json::Value::Number(number) => {
            GuestValue::Number(number.as_f64().unwrap_or(f64::NAN))
        }
        serde_json::Value::String(text) => GuestValue::string(text),
        serde_json::Value::Array(items) => {
            GuestValue::array(items.iter().map(json_to_guest_value).collect())
        }
        serde_json::Value::Object(map) => {
            let object = GuestValue::object("Object");
            for (key, entry) in map {
                object.put(key, json_to_guest_value(entry));
            }
            object
        }
    }
}

struct GuestTimer {
    callback: GuestValue,
    args: Vec<GuestValue>,
    repeat: bool,
    interval_ns: u64,
    deadline_ns: u64,
}

struct PublicPageBridge {
    host: Rc<RefCell<ChuzzPageRuntimeHost>>,
    timers: BTreeMap<u64, GuestTimer>,
    next_timer_id: u64,
    global: Option<GuestValue>,
    channels_pump: Option<GuestValue>,
    workers: BTreeMap<u64, PageWorker>,
    next_worker_id: u64,
    #[cfg(feature = "boa")]
    boa: Rc<RefCell<Option<BoaEvaluator>>>,
}

fn host_error_to_guest(error: HostError) -> GuestError {
    GuestError::new(error.name, error.message)
}

fn guest_to_host_value(value: &GuestValue) -> HostValue {
    match value {
        GuestValue::Undefined => HostValue::Undefined,
        GuestValue::Null => HostValue::Null,
        GuestValue::Bool(flag) => HostValue::Boolean(*flag),
        GuestValue::Number(number) => HostValue::Number(*number),
        GuestValue::String(units) => HostValue::Utf16(Rc::clone(units)),
        GuestValue::Object(object) => {
            let borrowed = object.borrow();
            if borrowed.kind == "Array" {
                HostValue::Array(borrowed.indexed.iter().map(guest_to_host_value).collect())
            } else {
                let mut record = BTreeMap::new();
                for (key, prop) in &borrowed.props {
                    if prop.enumerable {
                        record.insert(key.clone(), guest_to_host_value(&prop.value));
                    }
                }
                HostValue::Record(record)
            }
        }
    }
}

fn host_to_guest_value(value: HostValue) -> GuestValue {
    match value {
        HostValue::Undefined => GuestValue::Undefined,
        HostValue::Null => GuestValue::Null,
        HostValue::Boolean(flag) => GuestValue::Bool(flag),
        HostValue::Number(number) => GuestValue::Number(number),
        HostValue::Utf16(units) => GuestValue::String(units),
        HostValue::String(text) => GuestValue::string(&*text),
        HostValue::Buffer(buffer) => match buffer.as_bytes() {
            Ok(bytes) => GuestValue::array(
                bytes
                    .iter()
                    .map(|b| GuestValue::Number(f64::from(*b)))
                    .collect(),
            ),
            Err(_) => GuestValue::Null,
        },
        HostValue::Object(_) => GuestValue::object("Object"),
        HostValue::Array(items) => {
            GuestValue::array(items.into_iter().map(host_to_guest_value).collect())
        }
        HostValue::Record(record) => {
            let object = GuestValue::object("Object");
            for (key, entry) in record {
                object.put(&key, host_to_guest_value(entry));
            }
            object
        }
    }
}

fn build_storage_object(kind: &str, prefix: &str) -> GuestValue {
    let storage = GuestValue::object(kind);
    for method in ["getItem", "setItem", "removeItem", "clear", "key"] {
        storage.put(method, GuestValue::native(format!("{prefix}.{method}")));
    }
    storage
}

fn build_location_object(url: Option<&url::Url>) -> GuestValue {
    let location = GuestValue::object("Location");
    match url {
        Some(url) => {
            let origin = url.origin().ascii_serialization();
            let protocol = format!("{}:", url.scheme());
            let hostname = url.host_str().unwrap_or("");
            let port = url.port().map_or_else(String::new, |p| p.to_string());
            let host = if port.is_empty() {
                hostname.to_owned()
            } else {
                format!("{hostname}:{port}")
            };
            let search = url
                .query()
                .map_or_else(String::new, |query| format!("?{query}"));
            let hash = url
                .fragment()
                .map_or_else(String::new, |fragment| format!("#{fragment}"));
            location.put("href", GuestValue::string(url.as_str()));
            location.put("origin", GuestValue::string(&origin));
            location.put("protocol", GuestValue::string(&protocol));
            location.put("host", GuestValue::string(&host));
            location.put("hostname", GuestValue::string(hostname));
            location.put("port", GuestValue::string(&port));
            location.put("pathname", GuestValue::string(url.path()));
            location.put("search", GuestValue::string(&search));
            location.put("hash", GuestValue::string(&hash));
        }
        None => {
            location.put("href", GuestValue::string("about:blank"));
            location.put("origin", GuestValue::string("null"));
            location.put("protocol", GuestValue::string("about:"));
            location.put("host", GuestValue::string(""));
            location.put("hostname", GuestValue::string(""));
            location.put("port", GuestValue::string(""));
            location.put("pathname", GuestValue::string("blank"));
            location.put("search", GuestValue::string(""));
            location.put("hash", GuestValue::string(""));
        }
    }
    location
}

impl PublicPageBridge {
    fn schedule_guest_timer(
        &mut self,
        arguments: Vec<GuestValue>,
        repeat: bool,
    ) -> GuestResult<GuestValue> {
        let Some(callback) = arguments.first().cloned() else {
            return Err(GuestError::type_error("timer callback is required"));
        };
        let callable = matches!(
            callback.kind().as_str(),
            "Function" | "Native" | "BoundFunction"
        );
        if !callable {
            return Err(GuestError::type_error("timer callback must be callable"));
        }
        let delay_ms = arguments
            .get(1)
            .map(GuestValue::number_value)
            .filter(|n| n.is_finite() && *n >= 0.0)
            .unwrap_or(0.0);
        let delay_ms = if repeat { delay_ms.max(1.0) } else { delay_ms };
        let interval_ns = (delay_ms * 1_000_000.0) as u64;
        let id = self.next_timer_id;
        self.next_timer_id = id
            .checked_add(1)
            .ok_or_else(|| GuestError::new("QuotaExceededError", "timer id space exhausted"))?;
        let args = if arguments.len() > 2 {
            arguments[2..].to_vec()
        } else {
            Vec::new()
        };
        self.timers.insert(
            id,
            GuestTimer {
                callback,
                args,
                repeat,
                interval_ns,
                deadline_ns: nagoya::now_ns().saturating_add(interval_ns),
            },
        );
        Ok(GuestValue::Number(id as f64))
    }

    fn clear_guest_timer(&mut self, arguments: &[GuestValue]) {
        if let Some(id) = arguments.first().map(GuestValue::number_value)
            && id.is_finite()
            && id >= 0.0
        {
            self.timers.remove(&(id as u64));
        }
    }

    fn nearest_timer_deadline_ns(&self) -> Option<u64> {
        let host_deadline = self.host.borrow().next_timer_deadline_ns();
        let guest_deadline = self.timers.values().map(|t| t.deadline_ns).min();
        match (host_deadline, guest_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }
}

impl RuntimeBridge for PublicPageBridge {
    fn install(&mut self, global: &GuestValue) -> GuestResult<()> {
        self.global = Some(global.clone());
        let bindings = self.host.borrow().intrinsic_bindings();
        for binding in bindings {
            global.put(binding.name, GuestValue::native(binding.name));
        }
        global.put(
            "localStorage",
            build_storage_object("LocalStorage", "LocalStorage"),
        );
        global.put(
            "sessionStorage",
            build_storage_object("SessionStorage", "SessionStorage"),
        );

        let user_agent = self
            .host
            .borrow()
            .net_provider()
            .map(|net| net.user_agent())
            .unwrap_or("Chuzz")
            .to_owned();
        let navigator = crate::page_public_workers::build_guest_navigator(&user_agent, false);
        navigator.put("sendBeacon", GuestValue::native("Navigator.sendBeacon"));
        global.put("navigator", navigator);

        let base_url = self.host.borrow().base_url().ok().flatten().cloned();
        global.put("location", build_location_object(base_url.as_ref()));

        global.put("setTimeout", GuestValue::native("Timer.setTimeout"));
        global.put("clearTimeout", GuestValue::native("Timer.clearTimeout"));
        global.put("setInterval", GuestValue::native("Timer.setInterval"));
        global.put("clearInterval", GuestValue::native("Timer.clearInterval"));

        #[cfg(feature = "boa")]
        global.put("__chuzzBoaEval", GuestValue::native("__chuzzBoaEval"));
        global.put(
            "__chuzzChannelsRegisterPump",
            GuestValue::native("__chuzzChannelsRegisterPump"),
        );
        for name in [
            "__chuzzWorkerCreate",
            "__chuzzWorkerPost",
            "__chuzzWorkerTerminate",
            "__chuzzWorkerPollAll",
            "__chuzzPageNetSync",
        ] {
            global.put(name, GuestValue::native(name));
        }
        Ok(())
    }

    fn get(
        &mut self,
        _document: &mut BaseDocument,
        receiver: &GuestValue,
        key: &str,
    ) -> GuestResult<Option<GuestValue>> {
        match (receiver.kind().as_str(), key) {
            ("Document", "cookie") => {
                let value = self
                    .host
                    .borrow_mut()
                    .invoke_intrinsic("__chuzzCookieGet", &[])
                    .map_err(host_error_to_guest)?;
                Ok(Some(host_to_guest_value(value)))
            }
            ("LocalStorage", "length") => {
                let len = self
                    .host
                    .borrow_mut()
                    .local_storage_length()
                    .map_err(host_error_to_guest)?;
                Ok(Some(GuestValue::Number(len as f64)))
            }
            ("SessionStorage", "length") => {
                let value = self
                    .host
                    .borrow_mut()
                    .invoke_intrinsic("__chuzzSessionLength", &[])
                    .map_err(host_error_to_guest)?;
                Ok(Some(host_to_guest_value(value)))
            }
            _ => Ok(None),
        }
    }

    fn set(
        &mut self,
        _document: &mut BaseDocument,
        receiver: &GuestValue,
        key: &str,
        value: GuestValue,
    ) -> GuestResult<bool> {
        if receiver.kind() == "Document" && key == "cookie" {
            let assignment = host_to_host_text(value);
            self.host
                .borrow_mut()
                .invoke_intrinsic("__chuzzCookieSet", &[assignment])
                .map_err(host_error_to_guest)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn call(
        &mut self,
        _document: &mut BaseDocument,
        name: &str,
        _this: GuestValue,
        arguments: Vec<GuestValue>,
        _construct: bool,
    ) -> GuestResult<Option<GuestValue>> {
        #[cfg(feature = "boa")]
        if name == "__chuzzBoaEval" {
            let source = arguments
                .first()
                .map(GuestValue::text)
                .ok_or_else(|| GuestError::type_error("__chuzzBoaEval expects a source string"))?;
            return self
                .boa
                .borrow_mut()
                .get_or_insert_with(BoaEvaluator::new)
                .eval_guest_value(&source)
                .map(Some);
        }

        if name == "__chuzzChannelsRegisterPump" {
            let callback = arguments.first().cloned().unwrap_or(GuestValue::Undefined);
            if !matches!(
                callback.kind().as_str(),
                "Function" | "Native" | "BoundFunction"
            ) {
                return Err(GuestError::type_error(
                    "channel pump callback must be callable",
                ));
            }
            self.channels_pump = Some(callback);
            return Ok(Some(GuestValue::Undefined));
        }

        if name == "__chuzzWorkerCreate" {
            let url = arguments.first().map(GuestValue::text).unwrap_or_default();
            let id = self.next_worker_id;
            self.next_worker_id = id.wrapping_add(1).max(1);
            let wake = self.host.borrow().page_wake();
            let shared = Rc::new(RefCell::new(WorkerShared::default()));
            self.workers.insert(id, PageWorker::new(url, shared, wake));
            return Ok(Some(GuestValue::number(id as f64)));
        }
        if name == "__chuzzWorkerPost" {
            let id = arguments
                .first()
                .map(GuestValue::number_value)
                .unwrap_or(0.0) as u64;
            let wire = arguments.get(1).map(GuestValue::text).unwrap_or_default();
            if let Some(worker) = self.workers.get(&id) {
                worker.shared.borrow_mut().to_worker.push_back(wire);
                worker.wake.wake();
            }
            return Ok(Some(GuestValue::Undefined));
        }
        if name == "__chuzzWorkerTerminate" {
            let id = arguments
                .first()
                .map(GuestValue::number_value)
                .unwrap_or(0.0) as u64;
            self.workers.remove(&id);
            return Ok(Some(GuestValue::Undefined));
        }
        if name == "__chuzzWorkerPollAll" {
            let mut items = Vec::new();
            for (id, worker) in &self.workers {
                let mut shared = worker.shared.borrow_mut();
                while let Some(wire) = shared.to_page.pop_front() {
                    items.push(serde_json::json!({ "id": *id, "wire": wire }));
                }
            }
            let encoded = serde_json::to_string(&items).unwrap_or_else(|_| String::from("[]"));
            return Ok(Some(GuestValue::string(&encoded)));
        }
        if name == "__chuzzPageNetSync" {
            let raw = arguments.first().map(GuestValue::text).unwrap_or_default();
            let request = crate::page_public_workers::parse_net_request(&raw)
                .map_err(GuestError::type_error)?;
            let network = self
                .host
                .borrow()
                .script_network()
                .map_err(host_error_to_guest)?;
            let reply = crate::page_public_workers::perform_blocking(network, request);
            let encoded = serde_json::to_string(&crate::page_public_workers::encode_reply(reply))
                .unwrap_or_else(|_| String::from("{\"ok\":false,\"error\":\"encode failed\"}"));
            return Ok(Some(GuestValue::string(&encoded)));
        }

        match name {
            "Timer.setTimeout" => return self.schedule_guest_timer(arguments, false).map(Some),
            "Timer.setInterval" => return self.schedule_guest_timer(arguments, true).map(Some),
            "Timer.clearTimeout" | "Timer.clearInterval" => {
                self.clear_guest_timer(&arguments);
                return Ok(Some(GuestValue::Undefined));
            }
            "Navigator.sendBeacon" => return Ok(Some(GuestValue::Bool(true))),
            "Web.Image" => {
                let img = GuestValue::object("HTMLImageElement");
                if let Some(width) = arguments.first().map(GuestValue::number_value)
                    && width.is_finite()
                {
                    img.put("width", GuestValue::Number(width));
                }
                if let Some(height) = arguments.get(1).map(GuestValue::number_value)
                    && height.is_finite()
                {
                    img.put("height", GuestValue::Number(height));
                }
                return Ok(Some(img));
            }
            "LocalStorage.getItem" => {
                let key = arguments.first().map(GuestValue::text).unwrap_or_default();
                return self
                    .storage_get(&key)
                    .map(|opt| Some(opt.unwrap_or(GuestValue::Null)));
            }
            "LocalStorage.setItem" => {
                let key = arguments.first().map(GuestValue::text).unwrap_or_default();
                let val = arguments.get(1).cloned().unwrap_or(GuestValue::Undefined);
                self.storage_set(&key, val)?;
                return Ok(Some(GuestValue::Undefined));
            }
            "LocalStorage.removeItem" => {
                let key = arguments.first().map(GuestValue::text).unwrap_or_default();
                self.storage_remove(&key)?;
                return Ok(Some(GuestValue::Undefined));
            }
            "LocalStorage.clear" => {
                self.storage_clear()?;
                return Ok(Some(GuestValue::Undefined));
            }
            "LocalStorage.key" => {
                let index = arguments
                    .first()
                    .map(GuestValue::number_value)
                    .unwrap_or(0.0) as usize;
                let value = self
                    .host
                    .borrow_mut()
                    .local_storage_key(index)
                    .map_err(host_error_to_guest)?;
                return Ok(Some(value.map_or(GuestValue::Null, GuestValue::String)));
            }
            "SessionStorage.getItem"
            | "SessionStorage.setItem"
            | "SessionStorage.removeItem"
            | "SessionStorage.clear"
            | "SessionStorage.key" => {
                let intrinsic = match name {
                    "SessionStorage.getItem" => "__chuzzSessionGetItem",
                    "SessionStorage.setItem" => "__chuzzSessionSetItem",
                    "SessionStorage.removeItem" => "__chuzzSessionRemoveItem",
                    "SessionStorage.clear" => "__chuzzSessionClear",
                    _ => "__chuzzSessionKey",
                };
                let host_args: Vec<HostValue> = arguments.iter().map(guest_to_host_value).collect();
                let result = self
                    .host
                    .borrow_mut()
                    .invoke_intrinsic(intrinsic, &host_args)
                    .map_err(host_error_to_guest)?;
                return Ok(Some(host_to_guest_value(result)));
            }
            _ => {}
        }

        if self.host.borrow().intrinsic_arity(name).is_some() {
            let host_args: Vec<HostValue> = arguments.iter().map(guest_to_host_value).collect();
            let result = self
                .host
                .borrow_mut()
                .invoke_intrinsic(name, &host_args)
                .map_err(host_error_to_guest)?;
            return Ok(Some(host_to_guest_value(result)));
        }
        Ok(None)
    }

    fn poll(
        &mut self,
        _document: &mut BaseDocument,
        waker: Option<&Waker>,
        run_timers: bool,
    ) -> GuestResult<Vec<HostJob>> {
        let (worker_network, worker_base) = {
            let host = self.host.borrow();
            (
                host.script_network().ok(),
                host.base_url().ok().flatten().cloned(),
            )
        };
        let mut worker_posted = false;
        for worker in self.workers.values_mut() {
            if worker.realm.is_none() && worker.error.is_none() {
                match &worker_network {
                    Some(network) => match WorkerRealm::create(
                        &worker.url,
                        network.clone(),
                        worker_base.clone(),
                        worker.wake.clone(),
                        Rc::clone(&worker.shared),
                    ) {
                        Ok(realm) => worker.realm = Some(realm),
                        Err(error) => {
                            worker.error = Some(error);
                        }
                    },
                    None => {
                        worker.error = Some(String::from("script network unavailable"));
                    }
                }
            }
            if let Some(realm) = worker.realm.as_mut() {
                realm.pump();
            }
            if !worker.shared.borrow().to_page.is_empty() {
                worker_posted = true;
            }
        }
        let mut host_changed = false;
        {
            let mut host = self.host.borrow_mut();
            if !host.is_torn_down() {
                host_changed = host
                    .poll_with_timers(waker, run_timers)
                    .map_err(host_error_to_guest)?;
            }
        }
        let mut jobs = Vec::new();
        if (host_changed || worker_posted)
            && let Some(pump) = self.channels_pump.clone()
        {
            let this = self.global.clone().unwrap_or(GuestValue::Undefined);
            jobs.push(HostJob {
                callback: pump,
                this,
                args: Vec::new(),
            });
        }
        if run_timers {
            let now = nagoya::now_ns();
            let due_ids: Vec<u64> = self
                .timers
                .iter()
                .filter_map(|(id, timer)| (timer.deadline_ns <= now).then_some(*id))
                .collect();
            let this = self.global.clone().unwrap_or(GuestValue::Undefined);
            for id in due_ids {
                let Some(timer) = self.timers.get_mut(&id) else {
                    continue;
                };
                jobs.push(HostJob {
                    callback: timer.callback.clone(),
                    this: this.clone(),
                    args: timer.args.clone(),
                });
                if timer.repeat {
                    timer.deadline_ns = nagoya::now_ns().saturating_add(timer.interval_ns);
                } else {
                    self.timers.remove(&id);
                }
            }
        }
        Ok(jobs)
    }

    fn has_pending_jobs(&self) -> bool {
        self.nearest_timer_deadline_ns()
            .is_some_and(|deadline| deadline <= nagoya::now_ns())
            || self.workers.values().any(PageWorker::has_pending_work)
    }

    fn pending_task_count(&self) -> u64 {
        (self.host.borrow().timer_count() + self.timers.len()) as u64
    }

    fn teardown(&mut self) {
        self.timers.clear();
        self.global = None;
        self.channels_pump = None;
        self.workers.clear();
        self.host.borrow_mut().teardown_page_script_host();
    }
}

fn host_to_host_text(value: GuestValue) -> HostValue {
    match value {
        GuestValue::String(units) => HostValue::Utf16(units),
        other => HostValue::String(Rc::from(other.text())),
    }
}

impl NativeStorageBridge for PublicPageBridge {
    fn storage_get(&mut self, key: &str) -> GuestResult<Option<GuestValue>> {
        let key_units: Vec<u16> = key.encode_utf16().collect();
        self.host
            .borrow_mut()
            .local_storage_get(&key_units)
            .map(|value| value.map(GuestValue::String))
            .map_err(host_error_to_guest)
    }

    fn storage_set(&mut self, key: &str, value: GuestValue) -> GuestResult<()> {
        let key_units: Vec<u16> = key.encode_utf16().collect();
        let value_units: Vec<u16> = match value {
            GuestValue::String(units) => units.to_vec(),
            other => other.text().encode_utf16().collect(),
        };
        self.host
            .borrow_mut()
            .local_storage_set(&key_units, &value_units)
            .map_err(host_error_to_guest)
    }

    fn storage_remove(&mut self, key: &str) -> GuestResult<()> {
        let key_units: Vec<u16> = key.encode_utf16().collect();
        self.host
            .borrow_mut()
            .local_storage_remove(&key_units)
            .map_err(host_error_to_guest)
    }

    fn storage_clear(&mut self) -> GuestResult<()> {
        self.host
            .borrow_mut()
            .local_storage_clear()
            .map_err(host_error_to_guest)
    }
}

#[derive(Clone)]
struct PageScriptFetcher {
    net: crate::net_bridge::NetworkHost,
    prefetched: Arc<std::sync::Mutex<std::collections::HashMap<String, Result<String, String>>>>,
}

impl PageScriptFetcher {
    fn new(net: crate::net_bridge::NetworkHost) -> Self {
        Self {
            net,
            prefetched: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        }
    }

    async fn fetch_async(
        net: crate::net_bridge::NetworkHost,
        url: String,
    ) -> Result<String, String> {
        let reply = net
            .perform(crate::net_bridge::NetRequest {
                id: 0,
                url,
                method: String::from("GET"),
                headers: Vec::new(),
                body: None,
                credentials: String::from("same-origin"),
                no_cors_destination: Some("script"),
                initiator: None,
            })
            .await
            .map_err(|error| error.to_string())?;
        if !(200..300).contains(&reply.status) {
            return Err(format!("script request returned status {}", reply.status));
        }
        if reply.bytes.len() > 16 * 1024 * 1024 {
            return Err(String::from("script exceeds source byte limit"));
        }
        String::from_utf8(reply.bytes).map_err(|error| error.to_string())
    }

    fn prefetch_document_scripts(&self, doc: &blitz_dom::BaseDocument) {
        let Ok(nodes) = doc.query_selector_all("script") else {
            return;
        };
        let mut seen = std::collections::HashSet::new();
        let mut urls = Vec::new();
        {
            let cache = self.prefetched.lock().unwrap();
            for id in nodes {
                let Some(n) = doc.get_node(id) else { continue };
                let Some(el) = n.element_data() else { continue };
                if n.flags
                    .contains(blitz_dom::node::NodeFlags::IS_PARSER_INERT_SCRIPT)
                    || el.has_attr(blitz_dom::LocalName::from("nomodule"))
                    || el.name.ns.as_ref() != "http://www.w3.org/1999/xhtml"
                {
                    continue;
                }
                let Some(src) = el.attr(blitz_dom::LocalName::from("src")) else {
                    continue;
                };
                let Ok(url) = doc.url().join(src) else {
                    continue;
                };
                if !matches!(url.scheme(), "http" | "https") {
                    continue;
                }
                let key = url.to_string();
                if !cache.contains_key(&key) && seen.insert(key.clone()) {
                    urls.push(key);
                }
            }
        }
        if urls.is_empty() {
            return;
        }
        let results = nagoya::block_on(futures::future::join_all(urls.into_iter().map(|url| {
            let net = self.net.clone();
            async move {
                let res = Self::fetch_async(net, url.clone()).await;
                (url, res)
            }
        })));
        let mut cache = self.prefetched.lock().unwrap();
        for (url, res) in results {
            cache.insert(url, res);
        }
    }
}

impl blitz_script::ScriptFetcher for PageScriptFetcher {
    fn fetch(&self, url: &url::Url) -> Result<String, blitz_script::FetchError> {
        use blitz_script::FetchError;
        if let Some(cached) = self.prefetched.lock().unwrap().get(url.as_str()).cloned() {
            return cached.map_err(FetchError::InvalidData);
        }
        nagoya::block_on(Self::fetch_async(self.net.clone(), url.to_string()))
            .map_err(FetchError::InvalidData)
    }

    fn fetch_for_document(
        &self,
        url: &url::Url,
        document: Option<&url::Url>,
    ) -> Result<String, blitz_script::FetchError> {
        if matches!(url.scheme(), "http" | "https") {
            self.fetch(url)
        } else {
            blitz_script::DefaultScriptFetcher.fetch_for_document(url, document)
        }
    }
}

enum PublicDocument {
    Script(PublicScriptDocument),
    #[cfg(feature = "v8")]
    Plain(blitz_html::HtmlDocument),
}

impl PublicDocument {
    fn inner(&self) -> DocGuard<'_> {
        match self {
            Self::Script(doc) => doc.inner(),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => doc.inner(),
        }
    }

    fn inner_mut(&mut self) -> DocGuardMut<'_> {
        match self {
            Self::Script(doc) => doc.inner_mut(),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => doc.inner_mut(),
        }
    }

    fn execute_scripts(&mut self) -> Result<(), String> {
        match self {
            Self::Script(doc) => ScriptDocumentBackend::execute_scripts(doc),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Err(String::from("script document unavailable")),
        }
    }

    fn eval(&mut self, source: &str) -> Result<(), String> {
        match self {
            Self::Script(doc) => doc.eval(source),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Err(String::from("script document unavailable")),
        }
    }

    fn eval_named(&mut self, source: &str, name: &str) -> Result<(), String> {
        match self {
            Self::Script(doc) => doc.eval_named(source, name),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Err(String::from("script document unavailable")),
        }
    }

    fn eval_json(&mut self, source: &str) -> Result<serde_json::Value, String> {
        match self {
            Self::Script(doc) => doc.eval_json(source),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Err(String::from("script document unavailable")),
        }
    }

    fn dispatch_node_event(&mut self, node: NodeId, name: &str) -> Result<bool, String> {
        match self {
            Self::Script(doc) => doc.dispatch_node_event(node, name),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Err(String::from("script document unavailable")),
        }
    }

    fn dispatch_dom_event(&mut self, event: DomEvent) -> Result<(), String> {
        match self {
            Self::Script(doc) => doc.dispatch_dom_event(event),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Ok(()),
        }
    }

    fn handle_pointer_move_to_node(
        &mut self,
        event: BlitzPointerEvent,
        node: NodeId,
    ) -> Result<(), String> {
        match self {
            Self::Script(doc) => doc.handle_pointer_move_to_node(event, node),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Ok(()),
        }
    }

    fn handle_ui_event_to_node(&mut self, event: UiEvent, node: NodeId) -> Result<(), String> {
        match self {
            Self::Script(doc) => doc.handle_ui_event_to_node(event, node),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Ok(()),
        }
    }

    #[cfg(feature = "gui")]
    fn set_ipc_handler(&mut self, handler: Box<dyn Fn(String)>) -> Result<bool, String> {
        match self {
            Self::Script(doc) => doc.set_ipc_handler(handler).map(|()| true),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Ok(false),
        }
    }

    #[cfg(feature = "gui")]
    fn add_poll_hook(&mut self, hook: blitz_script::DocumentPollHook) -> Result<(), String> {
        match self {
            Self::Script(doc) => doc.add_poll_hook(hook),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Ok(()),
        }
    }

    fn has_pending_jobs(&self) -> bool {
        match self {
            Self::Script(doc) => doc.has_pending_jobs(),
            #[cfg(feature = "v8")]
            Self::Plain(_) => false,
        }
    }

    fn pending_task_count(&self) -> u64 {
        match self {
            Self::Script(doc) => doc.pending_task_count(),
            #[cfg(feature = "v8")]
            Self::Plain(_) => 0,
        }
    }

    fn take_last_error(&mut self) -> Option<String> {
        match self {
            Self::Script(doc) => doc.take_last_error(),
            #[cfg(feature = "v8")]
            Self::Plain(_) => None,
        }
    }

    fn diagnostic_batch(
        &self,
        console_after: u64,
        errors_after: u64,
        limit: usize,
    ) -> Result<DiagnosticBatch, String> {
        match self {
            Self::Script(doc) => doc.diagnostic_batch(console_after, errors_after, limit),
            #[cfg(feature = "v8")]
            Self::Plain(_) => Ok(DiagnosticBatch {
                console: DiagnosticStreamBatch {
                    entries: Vec::new(),
                    lost: 0,
                    next_sequence: console_after,
                },
                errors: DiagnosticStreamBatch {
                    entries: Vec::new(),
                    lost: 0,
                    next_sequence: errors_after,
                },
            }),
        }
    }

    fn poll(&mut self, context: Option<Context>) -> bool {
        match self {
            Self::Script(doc) => doc.poll(context),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => {
                doc.inner_mut().handle_messages();
                false
            }
        }
    }

    fn poll_for_settle(&mut self, context: Option<Context>, run_timers: bool) -> bool {
        match self {
            Self::Script(doc) => doc.poll_for_settle(context, run_timers),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => {
                doc.inner_mut().handle_messages();
                false
            }
        }
    }

    fn prepare_teardown(&mut self) {
        match self {
            Self::Script(doc) => doc.prepare_teardown(),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => doc.prepare_teardown(),
        }
    }

    fn dispose(self) -> Arc<blitz_dom::release::Teardown> {
        match self {
            Self::Script(doc) => Box::new(doc).dispose(),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => Box::new(doc).dispose(),
        }
    }

    fn set_page_visible(&mut self, visible: bool) {
        match self {
            Self::Script(doc) => doc.set_page_visible(visible),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => doc.set_page_visible(visible),
        }
    }

    fn freeze(&mut self) {
        match self {
            Self::Script(doc) => doc.freeze(),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => doc.freeze(),
        }
    }

    fn finish_restore(&mut self) {
        match self {
            Self::Script(doc) => doc.finish_restore(),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => doc.finish_restore(),
        }
    }

    fn resume(&mut self) {
        match self {
            Self::Script(doc) => doc.resume(),
            #[cfg(feature = "v8")]
            Self::Plain(doc) => doc.resume(),
        }
    }
}

/// Public page runtime driver backed by `ps-blitz-script::native::Guest` and
/// optional `ps-boa-engine`, or a direct V8 comparison realm.
pub(super) struct PagePublicDriver {
    #[cfg(feature = "v8")]
    v8: Option<crate::page_v8::Realm>,
    document: PublicDocument,
    script_fetcher: PageScriptFetcher,
    host: Rc<RefCell<ChuzzPageRuntimeHost>>,
    pending_frames: Rc<RefCell<Vec<HostFrame>>>,
    frame_revision: u64,
    #[cfg(feature = "boa")]
    boa: Rc<RefCell<Option<BoaEvaluator>>>,
    #[cfg(feature = "gui")]
    deferred_scripts: Vec<(Arc<str>, Arc<str>)>,
    was_discarded: bool,
    terminated: Option<String>,
    host_errors: Vec<DiagnosticEntry>,
    next_error_seq: u64,
}

#[cfg(not(feature = "ekojit"))]
pub(super) fn default_page_runtime_factory(
    html: Arc<str>,
    config: DocumentConfig,
    host: ChuzzPageRuntimeHost,
) -> Result<Box<dyn PageRuntimeDriver>, String> {
    Ok(Box::new(build_driver(html, config, host)?))
}

#[cfg(feature = "v8")]
pub(super) fn v8_factory(
    html: Arc<str>,
    mut config: DocumentConfig,
    mut host: ChuzzPageRuntimeHost,
) -> Result<Box<dyn PageRuntimeDriver>, String> {
    if config.net_provider.is_none() {
        config.net_provider =
            Some(Arc::clone(host.net_provider().map_err(|error| error.to_string())?) as _);
    }
    let pending_frames = Rc::new(RefCell::new(Vec::new()));
    let frame_queue = Rc::clone(&pending_frames);
    host.set_frame_sink(move |frame| {
        frame_queue.borrow_mut().push(frame);
        Ok(())
    })
    .map_err(|error| format!("could not install native page frame sink: {error}"))?;
    let host = Rc::new(RefCell::new(host));
    let mut html_doc = blitz_html::HtmlDocument::from_html(&html, config);
    let v8 = crate::page_v8::Realm::new(&mut html_doc.inner_mut())?;
    let script_fetcher = PageScriptFetcher::new(
        host.borrow()
            .script_network()
            .map_err(|error| error.to_string())?,
    );
    Ok(Box::new(PagePublicDriver {
        v8: Some(v8),
        document: PublicDocument::Plain(html_doc),
        script_fetcher,
        host,
        pending_frames,
        frame_revision: 0,
        #[cfg(feature = "boa")]
        boa: Rc::new(RefCell::new(None)),
        #[cfg(feature = "gui")]
        deferred_scripts: Vec::new(),
        was_discarded: false,
        terminated: None,
        host_errors: Vec::new(),
        next_error_seq: 1,
    }))
}

#[cfg_attr(feature = "ekojit", allow(dead_code))]
fn build_driver(
    html: Arc<str>,
    mut config: DocumentConfig,
    mut host: ChuzzPageRuntimeHost,
) -> Result<PagePublicDriver, String> {
    if config.net_provider.is_none() {
        config.net_provider =
            Some(Arc::clone(host.net_provider().map_err(|error| error.to_string())?) as _);
    }
    let script_fetcher = PageScriptFetcher::new(
        host.script_network().map_err(|error| error.to_string())?,
    );
    let pending_frames = Rc::new(RefCell::new(Vec::new()));
    let frame_queue = Rc::clone(&pending_frames);
    host.set_frame_sink(move |frame| {
        frame_queue.borrow_mut().push(frame);
        Ok(())
    })
    .map_err(|error| format!("could not install native page frame sink: {error}"))?;
    let host = Rc::new(RefCell::new(host));
    #[cfg(feature = "boa")]
    let boa = Rc::new(RefCell::new(None));
    let bridge = PublicPageBridge {
        host: Rc::clone(&host),
        timers: BTreeMap::new(),
        next_timer_id: 1,
        global: None,
        channels_pump: None,
        workers: BTreeMap::new(),
        next_worker_id: 1,
        #[cfg(feature = "boa")]
        boa: Rc::clone(&boa),
    };
    let guest_host = GuestHost(Guest::new(bridge));
    let mut document = BoundScriptDocument::new_bound_with_fetcher(
        html,
        config,
        guest_host,
        script_fetcher.clone(),
    )?;
    const IMAGE_SHIM: &str = r#"(function (g) {
  function Image(w, h) {
    this.width = w || 0;
    this.height = h || 0;
    this.naturalWidth = 0;
    this.naturalHeight = 0;
    this.complete = false;
    this.onload = null;
    this.onerror = null;
    this._listeners = { load: [], error: [] };
    this._src = '';
  }
  Image.prototype.addEventListener = function (type, fn) {
    if (typeof fn === 'function' && this._listeners[type]) {
      this._listeners[type].push(fn);
    }
  };
  Image.prototype.removeEventListener = function (type, fn) {
    if (this._listeners[type]) {
      this._listeners[type] = this._listeners[type].filter(function (f) { return f !== fn; });
    }
  };
  Object.defineProperty(Image.prototype, 'src', {
    get: function () { return this._src; },
    set: function (v) {
      this._src = String(v);
      this.complete = false;
      var self = this;
      g.setTimeout(function () {
        self.complete = true;
        if (self.naturalWidth === 0) { self.naturalWidth = self.width || 2; }
        if (self.naturalHeight === 0) { self.naturalHeight = self.height || 2; }
        var ev = { type: 'load', target: self };
        if (typeof self.onload === 'function') { self.onload(ev); }
        var list = self._listeners.load.slice();
        for (var i = 0; i < list.length; i++) { list[i].call(self, ev); }
      }, 0);
    }
  });
  g.Image = Image;
})(globalThis);"#;
    const WEBAPI_SHIM: &str = include_str!("js/webapi_shim.js");
    document.eval_named(IMAGE_SHIM, "chuzz:image-shim")?;
    document.eval_named(WEBAPI_SHIM, "chuzz:webapi-shim")?;
    Ok(PagePublicDriver {
        #[cfg(feature = "v8")]
        v8: None,
        document: PublicDocument::Script(document),
        script_fetcher,
        host,
        pending_frames,
        frame_revision: 0,
        #[cfg(feature = "boa")]
        boa,
        #[cfg(feature = "gui")]
        deferred_scripts: Vec::new(),
        was_discarded: false,
        terminated: None,
        host_errors: Vec::new(),
        next_error_seq: 1,
    })
}

impl PagePublicDriver {
    #[cfg(all(feature = "boa", test))]
    pub(crate) fn eval_boa_json(&mut self, source: &str) -> Result<serde_json::Value, String> {
        self.boa
            .borrow_mut()
            .get_or_insert_with(BoaEvaluator::new)
            .eval_json(source)
    }

    fn record_host_error(&mut self, message: String) {
        let seq = self.next_error_seq;
        self.next_error_seq += 1;
        self.host_errors.push(DiagnosticEntry {
            sequence: seq,
            order: seq,
            level: String::from("error"),
            message,
            stack: String::new(),
        });
        if self.host_errors.len() > 256 {
            self.host_errors.remove(0);
        }
    }

    fn inspect_execution_error(&mut self, error: String) -> String {
        #[cfg(feature = "v8")]
        if self.v8.is_some() {
            self.record_host_error(error.clone());
            return error;
        }
        if self.terminated.is_none()
            && (error.contains("script instruction budget exhausted")
                || error.contains("realm allocation limit exceeded")
                || error.contains("await resumption budget exhausted"))
        {
            let record = serde_json::json!({
                "budget_failure": {
                    "reason": "InstructionBudget",
                    "resource": "Instructions",
                    "scope": "Page",
                    "first_failure": 1,
                    "requested": 1,
                    "remaining": 0,
                }
            })
            .to_string();
            self.terminated = Some(record.clone());
            self.record_host_error(record);
        }
        error
    }

    fn ensure_not_terminated(&self) -> Result<(), String> {
        if let Some(reason) = &self.terminated {
            Err(format!("script realm terminated: {reason}"))
        } else {
            Ok(())
        }
    }

    fn drain_native_frames(&mut self) -> bool {
        let mut frames = std::mem::take(&mut *self.pending_frames.borrow_mut());
        let (host_frames, torn_down) = {
            let mut host = self.host.borrow_mut();
            let torn_down = host.is_torn_down();
            (host.drain_frames(), torn_down)
        };
        frames.extend(host_frames);
        if torn_down {
            return false;
        }
        let mut latest = BTreeMap::new();
        for frame in frames {
            latest.insert((frame.source, frame.target), frame);
        }
        let mut changed = false;
        for frame in latest.into_values() {
            changed |= self.install_native_frame(frame);
        }
        changed
    }

    fn install_native_frame(&mut self, frame: HostFrame) -> bool {
        if !matches!(
            frame.source,
            HostFrameSource::Canvas | HostFrameSource::WebGpu
        ) {
            return false;
        }
        let selector = format!("canvas[data-chuzz-canvas-handle=\"{}\"]", frame.target);
        let mut inner = self.document.inner_mut();
        let Ok(nodes) = inner.query_selector_all(&selector) else {
            return false;
        };
        if nodes.len() != 1 {
            return false;
        }
        let node_id = nodes[0];
        let Some(node) = inner.get_node_mut(node_id) else {
            return false;
        };
        if !node.flags.is_in_document() {
            return false;
        }
        let Some(element) = node.element_data_mut() else {
            return false;
        };
        if element.name.local.as_ref() != "canvas" {
            return false;
        }
        element.special_data = match frame.image {
            Some(image) => blitz_dom::node::SpecialElementData::Image(Box::new(
                blitz_dom::node::ImageData::Raster(image.as_ref().clone()),
            )),
            None => blitz_dom::node::SpecialElementData::None,
        };
        self.frame_revision = self.frame_revision.wrapping_add(1);
        inner.mutate().set_attribute(
            node_id,
            blitz_dom::QualName::new(
                None,
                blitz_dom::Namespace::from(""),
                blitz_dom::LocalName::from("data-chuzz-raster-revision"),
            ),
            &self.frame_revision.to_string(),
        );
        true
    }
}

impl PageRuntimeDriver for PagePublicDriver {
    fn host(&self) -> Ref<'_, ChuzzPageRuntimeHost> {
        self.host.borrow()
    }

    fn host_mut(&mut self) -> RefMut<'_, ChuzzPageRuntimeHost> {
        self.host.borrow_mut()
    }

    #[cfg(feature = "gui")]
    fn application_host(&self) -> Arc<dyn izumo::DocumentHost> {
        static HOST: OnceLock<Arc<PageDocumentHost>> = OnceLock::new();
        HOST.get_or_init(|| Arc::new(PageDocumentHost)).clone()
    }

    #[cfg(feature = "gui")]
    fn defer_named_script(&mut self, source: Arc<str>, name: Arc<str>) {
        self.deferred_scripts.push((source, name));
    }

    fn set_initial_script_budget(&mut self, _budget: std::time::Duration) -> Result<(), String> {
        #[cfg(feature = "v8")]
        if let Some(v8) = &mut self.v8 {
            v8.budget = _budget;
        }
        Ok(())
    }

    fn set_was_discarded(&mut self, discarded: bool) {
        self.was_discarded = discarded;
    }

    fn begin_restore(&mut self, _budget: std::time::Duration) {
        self.was_discarded = false;
    }

    fn execute_scripts(&mut self) -> Result<(), String> {
        self.ensure_not_terminated()?;
        self.script_fetcher
            .prefetch_document_scripts(&self.document.inner());
        #[cfg(feature = "v8")]
        if let Some(v8) = &mut self.v8 {
            let result = v8.execute(&mut self.document.inner_mut(), &self.script_fetcher);
            return result.map_err(|error| self.inspect_execution_error(error));
        }

        for (index, script) in crate::init_scripts::snapshot().into_iter().enumerate() {
            if let Err(error) = self
                .document
                .eval_named(&script, &format!("<init-script-{index}>"))
            {
                self.record_host_error(format!("init script {index} failed: {error}"));
            }
        }

        let result = self
            .document
            .execute_scripts()
            .map_err(|error| self.inspect_execution_error(error));
        if let Some(last_error) = self.document.take_last_error() {
            self.record_host_error(last_error);
        }
        result
    }

    fn eval(&mut self, source: &str) -> Result<(), String> {
        self.ensure_not_terminated()?;
        #[cfg(feature = "v8")]
        if let Some(v8) = &mut self.v8 {
            let result = {
                v8.run(&mut self.document.inner_mut(), source, false)
                    .map(|_| ())
            };
            return result.map_err(|error| self.inspect_execution_error(error));
        }

        self.document
            .eval(source)
            .map_err(|error| self.inspect_execution_error(error))
    }

    fn eval_named(&mut self, source: &str, name: &str) -> Result<(), String> {
        self.ensure_not_terminated()?;
        #[cfg(feature = "v8")]
        if let Some(v8) = &mut self.v8 {
            let result = {
                v8.run(&mut self.document.inner_mut(), source, false)
                    .map(|_| ())
            };
            return result.map_err(|error| self.inspect_execution_error(error));
        }

        self.document
            .eval_named(source, name)
            .map_err(|error| self.inspect_execution_error(error))
    }

    fn eval_json(&mut self, source: &str) -> Result<serde_json::Value, String> {
        self.ensure_not_terminated()?;
        #[cfg(feature = "v8")]
        if let Some(v8) = &mut self.v8 {
            let result = { v8.run(&mut self.document.inner_mut(), source, true) };
            return result.map_err(|error| self.inspect_execution_error(error));
        }

        match self.document.eval_json(source) {
            Ok(value) => Ok(value),
            #[cfg(feature = "boa")]
            Err(guest_err) if guest_err.contains("SyntaxError") => self
                .boa
                .borrow_mut()
                .get_or_insert_with(BoaEvaluator::new)
                .eval_json(source)
                .map_err(|_| guest_err),
            Err(error) => Err(self.inspect_execution_error(error)),
        }
    }

    fn has_pending_jobs(&self) -> bool {
        self.document.has_pending_jobs()
            || self
                .host
                .borrow()
                .next_timer_deadline_ns()
                .is_some_and(|deadline| deadline <= nagoya::now_ns())
    }

    fn pending_task_count(&self) -> u64 {
        self.document.pending_task_count() + self.host.borrow().timer_count() as u64
    }

    fn report_runtime_error(&mut self, error: String) {
        self.record_host_error(error);
    }

    fn terminated_realm(&mut self) -> Option<String> {
        self.terminated.clone()
    }

    fn dispatch_node_event(&mut self, node: NodeId, name: &str) -> Result<bool, String> {
        self.ensure_not_terminated()?;
        #[cfg(feature = "v8")]
        if let Some(v8) = &mut self.v8 {
            let result = v8.dispatch(&mut self.document.inner_mut(), node, name);
            return result.map_err(|error| self.inspect_execution_error(error));
        }

        self.document
            .dispatch_node_event(node, name)
            .map_err(|error| self.inspect_execution_error(error))
    }

    fn diagnostic_batch(
        &mut self,
        console_after: u64,
        errors_after: u64,
        limit: usize,
    ) -> Result<PageDiagnosticBatch, String> {
        let guest_batch = self
            .document
            .diagnostic_batch(console_after, errors_after, limit)?;
        let mut combined_errors = guest_batch.errors.entries;
        for entry in &self.host_errors {
            let seq = entry.sequence.saturating_add(100_000);
            if seq > errors_after {
                let mut cloned = entry.clone();
                cloned.sequence = seq;
                cloned.order = seq;
                combined_errors.push(cloned);
            }
        }
        combined_errors.truncate(limit.clamp(1, 1000));
        let next_sequence = combined_errors
            .last()
            .map_or(guest_batch.errors.next_sequence, |entry| entry.sequence);
        Ok(DiagnosticBatch {
            console: guest_batch.console,
            errors: DiagnosticStreamBatch {
                entries: combined_errors,
                lost: guest_batch.errors.lost,
                next_sequence,
            },
        })
    }

    fn poll_runtime(&mut self, context: Option<Context>) -> Result<bool, String> {
        if self.terminated.is_some() {
            return Ok(false);
        }
        #[cfg(feature = "gui")]
        for (source, name) in std::mem::take(&mut self.deferred_scripts) {
            self.eval_named(&source, &name)?;
        }
        let mut work = self.document.poll(context);
        work |= self.drain_native_frames();
        Ok(work)
    }

    fn poll_runtime_for_settle(
        &mut self,
        context: Option<Context>,
        run_timers: bool,
    ) -> Result<bool, String> {
        if self.terminated.is_some() {
            return Ok(false);
        }
        #[cfg(feature = "gui")]
        for (source, name) in std::mem::take(&mut self.deferred_scripts) {
            self.eval_named(&source, &name)?;
        }
        let mut work = self.document.poll_for_settle(context, run_timers);
        if let Some(last_error) = self.document.take_last_error() {
            self.record_host_error(last_error);
        }
        work |= self.drain_native_frames();
        Ok(work)
    }
}

impl Document for PagePublicDriver {
    fn inner(&self) -> DocGuard<'_> {
        self.document.inner()
    }

    fn inner_mut(&mut self) -> DocGuardMut<'_> {
        self.document.inner_mut()
    }

    fn handle_ui_event(&mut self, event: UiEvent) {
        #[cfg(feature = "v8")]
        if let Some(realm) = &mut self.v8 {
            let mut error = None;
            blitz_dom::EventDriver::new(
                &mut *self.document.inner_mut(),
                crate::page_v8::Events(realm, &mut error),
            )
            .handle_ui_event(event);
            if let Some(e) = error {
                self.record_host_error(e);
            }
            return;
        }

        match &mut self.document {
            PublicDocument::Script(document) => document.handle_ui_event(event),
            #[cfg(feature = "v8")]
            PublicDocument::Plain(_) => {}
        }
    }

    fn poll(&mut self, context: Option<Context>) -> bool {
        match PageRuntimeDriver::poll_runtime(self, context) {
            Ok(work) => work,
            Err(error) => {
                self.report_runtime_error(error);
                false
            }
        }
    }

    fn poll_for_settle(&mut self, context: Option<Context>, run_timers: bool) -> bool {
        match PageRuntimeDriver::poll_runtime_for_settle(self, context, run_timers) {
            Ok(work) => work,
            Err(error) => {
                self.report_runtime_error(error);
                false
            }
        }
    }

    fn prepare_teardown(&mut self) {
        self.document.prepare_teardown();
    }

    fn dispose(self: Box<Self>) -> Arc<blitz_dom::release::Teardown> {
        let Self { document, .. } = *self;
        document.dispose()
    }

    fn set_page_visible(&mut self, visible: bool) {
        self.document.set_page_visible(visible);
    }

    fn freeze(&mut self) {
        self.document.freeze();
    }

    fn finish_restore(&mut self) {
        self.document.finish_restore();
    }

    fn resume(&mut self) {
        self.document.resume();
    }
}

impl blitz_control_protocol::ControlScriptBackend for PagePublicDriver {
    fn dispatch_dom_event(&mut self, event: DomEvent) {
        #[cfg(feature = "v8")]
        if let Some(realm) = &mut self.v8 {
            let mut error = None;
            blitz_dom::EventDriver::new(
                &mut *self.document.inner_mut(),
                crate::page_v8::Events(realm, &mut error),
            )
            .handle_dom_event(event);
            if let Some(e) = error {
                self.record_host_error(e);
            }
            return;
        }

        if let Err(error) = self.document.dispatch_dom_event(event) {
            self.report_runtime_error(error);
        }
    }

    fn handle_pointer_move_to_node(&mut self, event: BlitzPointerEvent, node: NodeId) {
        #[cfg(feature = "v8")]
        if let Some(realm) = &mut self.v8 {
            let mut error = None;
            blitz_dom::EventDriver::new(
                &mut *self.document.inner_mut(),
                crate::page_v8::Events(realm, &mut error),
            )
            .handle_pointer_move_to_node(&event, node);
            if let Some(e) = error {
                self.record_host_error(e);
            }
            return;
        }

        if let Err(error) = self.document.handle_pointer_move_to_node(event, node) {
            self.report_runtime_error(error);
        }
    }

    fn handle_ui_event_to_node(&mut self, event: UiEvent, node: NodeId) {
        #[cfg(feature = "v8")]
        if let Some(realm) = &mut self.v8 {
            let mut error = None;
            blitz_dom::EventDriver::new(
                &mut *self.document.inner_mut(),
                crate::page_v8::Events(realm, &mut error),
            )
            .handle_ui_event_to_node(event, node);
            if let Some(e) = error {
                self.record_host_error(e);
            }
            return;
        }

        if let Err(error) = self.document.handle_ui_event_to_node(event, node) {
            self.report_runtime_error(error);
        }
    }

    fn script_metrics(&self) -> Option<blitz_control_protocol::ScriptMetrics> {
        None
    }
}

#[cfg(feature = "gui")]
struct PageDocumentHost;

#[cfg(feature = "gui")]
fn page_ref(document: &dyn Document) -> Option<&PagePublicDriver> {
    let any = document as &dyn Any;
    any.downcast_ref::<PagePublicDriver>().or_else(|| {
        any.downcast_ref::<crate::page_document::PageDocument>()?
            .driver_any()
            .downcast_ref()
    })
}

#[cfg(feature = "gui")]
fn page_mut(document: &mut dyn Document) -> Option<&mut PagePublicDriver> {
    let any = document as &mut dyn Any;
    if any.is::<PagePublicDriver>() {
        return any.downcast_mut();
    }
    any.downcast_mut::<crate::page_document::PageDocument>()?
        .driver_any_mut()
        .downcast_mut()
}

#[cfg(feature = "gui")]
fn host_error(code: &str, message: &str) -> blitz_control_protocol::DebugResponse {
    blitz_control_protocol::DebugResponse::Error(blitz_control_protocol::DebugError {
        code: code.to_owned(),
        message: message.to_owned(),
    })
}

#[cfg(feature = "gui")]
impl izumo::DocumentHost for PageDocumentHost {
    fn current_url(&self, document: &dyn Document) -> Option<Url> {
        page_ref(document).map(|_| document.inner().url().clone())
    }

    fn eval(&self, document: &mut dyn Document, source: &str) {
        if let Some(page) = page_mut(document)
            && let Err(error) = page.eval(source)
        {
            page.report_runtime_error(error);
        }
    }

    fn eval_json(
        &self,
        document: &mut dyn Document,
        source: &str,
    ) -> Result<serde_json::Value, String> {
        page_mut(document)
            .ok_or_else(|| String::from("document is not owned by the page runtime"))?
            .eval_json(source)
    }

    fn set_ipc_handler(&self, document: &mut dyn Document, handler: Box<dyn Fn(String)>) {
        if let Some(page) = page_mut(document) {
            match page.document.set_ipc_handler(handler) {
                Ok(true) => {
                    if let Err(error) = page.document.eval_named(IZUMO_IPC_SHIM, "chuzz:izumo-ipc")
                    {
                        page.report_runtime_error(error);
                    }
                }
                Ok(false) => {}
                Err(error) => page.report_runtime_error(error),
            }
        }
    }

    fn add_poll_hook(&self, document: &mut dyn Document, mut hook: izumo::DocumentPollHook) {
        if let Some(page) = page_mut(document) {
            let wrapped: blitz_script::DocumentPollHook = Box::new(move |doc, cx| hook(doc, cx));
            if let Err(error) = page.document.add_poll_hook(wrapped) {
                page.report_runtime_error(error);
            }
        }
    }

    #[cfg(feature = "debug-control")]
    fn service_debug_controller(
        &self,
        _document: &mut dyn Document,
        _controller: &mut blitz_script::DebugController,
        _animation_time: f64,
    ) -> bool {
        false
    }

    fn agent(
        &self,
        document: &mut dyn Document,
        control: &mut blitz_control_protocol::in_process::DocumentControl,
        request: blitz_control_protocol::AgentControlRequest,
    ) -> blitz_control_protocol::DebugResponse {
        match page_mut(document) {
            Some(page) => control.agent(page, request),
            None => host_error(
                "unsupportedDocument",
                "document is not owned by the page runtime",
            ),
        }
    }

    fn diagnostics(
        &self,
        document: &mut dyn Document,
        control: &mut blitz_control_protocol::in_process::DocumentControl,
        request: blitz_control_protocol::DiagnosticsRequest,
    ) -> blitz_control_protocol::DebugResponse {
        use blitz_control_protocol::{
            DebugResponse, DiagnosticsRequest, RevisionSet, SnapshotRequest,
        };
        let Some(page) = page_mut(document) else {
            return host_error(
                "unsupportedDocument",
                "document is not owned by the page runtime",
            );
        };
        match request {
            DiagnosticsRequest::Observe { .. } => DebugResponse::Ack,
            DiagnosticsRequest::Capture(request) => match control.capture(page, request) {
                Ok(image) => DebugResponse::Captured(image),
                Err(error) => DebugResponse::Error(error),
            },
            DiagnosticsRequest::Snapshot(request) => {
                let revision = control.next_revision();
                match blitz_control_protocol::document::snapshot_document(page, request, revision) {
                    Ok(snapshot) => DebugResponse::Snapshot(snapshot),
                    Err(error) => DebugResponse::Error(error),
                }
            }
            DiagnosticsRequest::Metrics => {
                let revision = control.next_revision();
                match blitz_control_protocol::document::snapshot_document(
                    page,
                    SnapshotRequest {
                        include_dom: false,
                        include_layout: false,
                        include_computed_style: false,
                        node_ids: Vec::new(),
                    },
                    revision,
                ) {
                    Ok(snapshot) => DebugResponse::Metrics(snapshot.metrics),
                    Err(error) => DebugResponse::Error(error),
                }
            }
            DiagnosticsRequest::WaitForIdle => {
                match blitz_control_protocol::in_process::settle(page) {
                    Ok(()) => DebugResponse::Idle(RevisionSet {
                        document: control.revision(),
                        style: control.revision(),
                        layout: control.revision(),
                        paint: control.revision(),
                    }),
                    Err(error) => DebugResponse::Error(error),
                }
            }
            DiagnosticsRequest::Evaluate { script } => match page.eval_json(&script) {
                Ok(value) => DebugResponse::Evaluated(value),
                Err(message) => host_error("scriptError", &message),
            },
            _ => host_error(
                "unsupportedRequest",
                "the public page backend does not implement this diagnostics operation",
            ),
        }
    }

    fn diagnostic_batch(
        &self,
        document: &dyn Document,
        console_after: u64,
        errors_after: u64,
        limit: usize,
    ) -> blitz_script::DiagnosticBatch {
        let empty = |next_sequence| blitz_script::DiagnosticStreamBatch {
            entries: Vec::new(),
            lost: 0,
            next_sequence,
        };
        page_ref(document)
            .and_then(|page| {
                page.document
                    .diagnostic_batch(console_after, errors_after, limit)
                    .ok()
            })
            .unwrap_or_else(|| DiagnosticBatch {
                console: empty(console_after),
                errors: empty(errors_after),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document_loader::NetProvider;
    use crate::net_bridge::PageWake;
    use crate::page_document::PageDocument;
    use crate::script_host::HostInstallContext;
    use blitz_traits::net::AbortSignal;

    fn test_page(html: &str) -> PageDocument {
        engine_page(html, crate::page_document::PageEngine::Default)
    }
    fn engine_page(html: &str, engine: crate::page_document::PageEngine) -> PageDocument {
        crate::install_crypto_provider();
        let net = Arc::new(NetProvider::new(None));
        let host_config = HostInstallContext {
            net,
            base: Some(url::Url::parse("https://example.invalid/").unwrap()),
            deadline: std::time::Duration::from_secs(5),
            wake: PageWake::default(),
            lifetime: blitz_dom::release::Teardown::new(),
            signal: AbortSignal::default(),
            frame: None,
            session_backing: None,
        };
        PageDocument::from_html_for_engine(
            Arc::from(html),
            DocumentConfig::default(),
            host_config,
            engine,
        )
        .expect("construct public page document")
    }

    #[test]
    fn public_guest_executes_dom_scripts_and_events() {
        let mut page = test_page(
            r#"<!doctype html>
            <html><body>
              <div id="status">initial</div>
              <button id="btn">Go</button>
              <script>
                var count = 0;
                var btn = document.getElementById('btn');
                btn.addEventListener('click', function () {
                  count = count + 1;
                  document.getElementById('status').textContent = 'clicked:' + count;
                });
              </script>
            </body></html>"#,
        );
        page.execute_scripts().expect("execute inline script");
        let button_id = page
            .inner()
            .query_selector("#btn")
            .expect("query selector")
            .expect("button node");
        page.dispatch_node_event(button_id, "click")
            .expect("dispatch click");
        assert_eq!(
            page.eval_json("document.getElementById('status').textContent")
                .expect("read updated status"),
            serde_json::json!("clicked:1")
        );
    }

    #[test]
    fn public_guest_supports_local_storage_roundtrip() {
        let mut page = test_page("<!doctype html><body></body>");
        page.execute_scripts().expect("execute empty page");
        page.eval("localStorage.setItem('theme', 'obsidian');")
            .expect("set localStorage");
        assert_eq!(
            page.eval_json("localStorage.getItem('theme')")
                .expect("get localStorage"),
            serde_json::json!("obsidian")
        );
    }

    #[cfg(feature = "boa")]
    #[test]
    fn public_boa_evaluates_es2023_and_bridges_dom() {
        let mut page = test_page(r#"<!doctype html><body><div id="out"></div></body>"#);
        page.execute_scripts().expect("execute scripts");
        page.eval(
            r#"
            var computed = __chuzzBoaEval("const nums = [1, 2, 3, 4]; nums.map(x => x * 10).reduce((a, b) => a + b, 0)");
            document.getElementById('out').textContent = 'boa:' + computed;
            "#,
        )
        .expect("bridge boa eval into DOM");
        assert_eq!(
            page.eval_json("document.getElementById('out').textContent")
                .expect("read DOM updated from boa"),
            serde_json::json!("boa:100")
        );

        let driver = page
            .driver_any_mut()
            .downcast_mut::<PagePublicDriver>()
            .expect("downcast PagePublicDriver");
        let direct = driver
            .eval_boa_json("({ ok: true, sum: [2, 3, 5].reduce((a, b) => a + b, 0) })")
            .expect("direct boa eval");
        assert_eq!(direct, serde_json::json!({ "ok": true, "sum": 10 }));
        let bounded = driver.eval_boa_json("while (true) {}");
        assert!(bounded.is_err(), "infinite loop must hit Boa runtime limit");
    }
    #[cfg(feature = "v8")]
    #[test]
    fn comparison_realms_keep_independent_globals_and_live_dom() {
        use crate::page_document::PageEngine;
        let html = r#"<html><head><title>Compare</title></head><body><div id="out"></div>
            <script>var counter=10; document.getElementById('out').textContent='ready';</script></body></html>"#;
        let mut primary = engine_page(html, PageEngine::Default);
        let mut reference = engine_page(html, PageEngine::V8);
        primary.execute_scripts().unwrap();
        reference.execute_scripts().unwrap();
        assert_eq!(primary.eval_json("++counter").unwrap(), 11);
        assert_eq!(reference.eval_json("counter").unwrap(), 10);
        reference.eval("globalThis.counter=42; Promise.resolve().then(()=>document.getElementById('out').textContent=String(counter))").unwrap();
        assert_eq!(reference.eval_json("typeof BigInt(1)").unwrap(), "bigint");
        assert_eq!(primary.eval_json("counter").unwrap(), 11);
        for (page, text) in [(&primary, "ready"), (&reference, "42")] {
            let doc = page.inner();
            assert_eq!(
                doc.get_node(doc.get_element_by_id("out").unwrap())
                    .unwrap()
                    .text_content(),
                text
            );
        }
        let mut second = engine_page(html, PageEngine::V8);
        second.execute_scripts().unwrap();
        drop(reference);
        assert_eq!(second.eval_json("counter").unwrap(), 10);
        second
            .set_initial_script_budget(std::time::Duration::from_millis(100))
            .unwrap();
        assert!(second.eval("while(true){}").is_err());
        assert_eq!(primary.eval_json("counter").unwrap(), 11);
    }

    #[cfg(feature = "v8")]
    #[test]
    fn comparison_fixture_matches_before_and_after_click() {
        use crate::page_document::PageEngine;
        for engine in [PageEngine::Default, PageEngine::V8] {
            let mut page = engine_page(include_str!("engine_comparison.html"), engine);
            page.execute_scripts().unwrap();
            let again = page.inner().get_element_by_id("again").unwrap();
            for repeat in [false, true] {
                if repeat {
                    page.eval("document.getElementById('check').textContent='pending'")
                        .unwrap();
                    page.dispatch_node_event(again, "click").unwrap();
                }
                assert_eq!(
                    page.eval_json("document.getElementById('check').textContent")
                        .unwrap(),
                    "PASS / 929572",
                    "{engine:?}"
                );
                let elapsed = page
                    .eval_json("document.getElementById('time').textContent")
                    .unwrap();
                assert!(
                    elapsed.as_str().unwrap().ends_with(" ms"),
                    "{engine:?}: {elapsed}"
                );
                println!("{engine:?} {elapsed}");
            }
        }
    }
}
