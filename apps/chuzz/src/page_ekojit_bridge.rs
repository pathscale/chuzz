//! Persistent bridge from the Ekojit page realm to Chuzz's native page host.
//!
//! This adapter borrows the document's existing realm. Guest callbacks are
//! always queued by the Chuzz host and are entered only from the realm poll
//! hook, after native host polling has returned.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use blitz_script_ekojit::embedder::{
    HostHandle as EkojitHandle, HostValue as EkojitValue, RealmHost,
};
use ekojit::native::NativeFailure;

use crate::page_document::poll_phase;
use crate::page_script_host::ChuzzPageRuntimeHost;
use crate::script_host::{HostBuffer, HostCallbackId, HostError, HostObject, HostValue};

use crate::page_ekojit_channels as channels;

const STATE_KEY: &str = "chuzz.page.runtime.bridge";
const WORKER_BASE_KEY: &str = "chuzz.worker.base_url";

struct WorkerBaseUrl(String);

// Keep this protocol in lockstep with Izumo's local IPC shim. The native
// document driver calls `install_ipc` before it polls deferred chrome scripts,
// so this object is present before any chrome module chooses its API client.
// Only the GUI build installs it; headless builds have no IPC peer.
#[cfg(feature = "gui")]
const IZUMO_IPC_SHIM: &str = r#"
(function (global) {
  "use strict";
  var pending = new Map();
  var listeners = new Map();
  var nextRequestId = 1;
  var nextListenerId = 1;

  function invoke(cmd, args) {
    if (typeof cmd !== "string" || cmd.trim().length === 0) {
      return Promise.reject(new TypeError("izumo command must be nonempty"));
    }
    if (nextRequestId > Number.MAX_SAFE_INTEGER) {
      return Promise.reject(new Error("izumo request ids exhausted"));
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
    if (nextListenerId > Number.MAX_SAFE_INTEGER) {
      return Promise.reject(new Error("izumo listener ids exhausted"));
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

  global.ipc = {
    postMessage: function (message) {
      __chuzzIpcPostMessage(String(message));
    }
  };
  global.__IZUMO__ = Object.freeze({ invoke: invoke, listen: listen, _reply: reply, _emit: emit });
})(globalThis);
"#;

#[derive(Clone)]
struct OpaqueGuestHandle(EkojitHandle);

#[derive(Clone)]
struct RetainedGuestCallback {
    host_callback: HostCallbackId,
    guest_callback: EkojitHandle,
}

struct QueuedInvocation {
    callback: EkojitHandle,
    args: Vec<HostValue>,
}

struct BridgeState {
    started: std::time::Instant,
    time_origin_ms: f64,
    host: Rc<RefCell<ChuzzPageRuntimeHost>>,
    callback_queue: RefCell<VecDeque<QueuedInvocation>>,
    callbacks: RefCell<HashMap<String, RetainedGuestCallback>>,
    objects: RefCell<HashMap<String, Weak<OpaqueGuestHandle>>>,
    channels_pump: RefCell<Option<EkojitHandle>>,
}

impl BridgeState {
    fn new(host: Rc<RefCell<ChuzzPageRuntimeHost>>) -> Self {
        Self {
            started: std::time::Instant::now(),
            time_origin_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |value| value.as_secs_f64() * 1000.0),
            host,
            callback_queue: RefCell::new(VecDeque::new()),
            callbacks: RefCell::new(HashMap::new()),
            objects: RefCell::new(HashMap::new()),
            channels_pump: RefCell::new(None),
        }
    }
}

/// Install all Chuzz intrinsics and persistent callbacks on this document's
/// existing Ekojit realm, using exactly the supplied page runtime host.
pub fn install(
    document: &mut blitz_script_ekojit::EkojitDocument,
    host: Rc<RefCell<ChuzzPageRuntimeHost>>,
) -> Result<(), String> {
    let state = Rc::new(BridgeState::new(host));
    let bindings = state.host.borrow().intrinsic_bindings();
    document
        .with_realm_host(|realm| {
            realm.set_state(STATE_KEY, Rc::clone(&state))?;
            realm.set_poll_hook(Some(poll_hook))?;
            realm.register_intrinsic("__ekojitDocumentCookieGet", 0, cookie_get)?;
            realm.register_intrinsic("__ekojitDocumentCookieSet", 1, cookie_set)?;
            realm.register_intrinsic("__chuzzFormatDecimal", 2, format_decimal)?;
            realm.register_intrinsic("__chuzzMonotonicNow", 0, monotonic_now)?;
            realm.register_intrinsic("__chuzzTimeOrigin", 0, time_origin)?;
            realm.register_intrinsic("__chuzzResourceTimings", 0, resource_timings)?;
            if crate::profile::enabled() {
                realm.register_intrinsic("__chuzzProfileMark", 3, profile_mark)?;
            }
            realm.register_intrinsic("__chuzzRuntimeDiagnostics", 0, runtime_diagnostics)?;
            realm.register_intrinsic("__chuzzBrowserEnvironment", 0, browser_environment)?;
            realm.register_intrinsic("__chuzzBootstrapSource", 1, bootstrap_source)?;
            install_network_codecs(realm)?;
            for binding in bindings {
                realm.register_intrinsic(binding.name, binding.arity, intrinsic_trampoline)?;
            }
            realm.register_intrinsic("__chuzzChannelsRegisterPump", 1, channels_register_pump)?;
            Ok(())
        })
        .map_err(native_error)?;
    channels::install(document)?;
    let (net, wake) = {
        let host = state.host.borrow();
        (host.net_provider().map(Arc::clone), host.page_wake())
    };
    match net {
        // Dedicated Workers are enabled by default; set CHUZZ_WORKERS=0 to disable.
        Ok(_) if std::env::var_os("CHUZZ_WORKERS").is_some_and(|value| value == "0") => Ok(()),
        Ok(net) => crate::page_ekojit_workers::install_page(document, net, wake),
        // Without a page network provider there is nothing to load a worker script from.
        Err(_) => Ok(()),
    }
}

pub(super) async fn install_worker_network(
    document: &mut blitz_script_ekojit::EkojitDocument,
    config: crate::script_host::HostInstallContext,
    worker_url: &str,
) -> Result<(), String> {
    let host = ChuzzPageRuntimeHost::new_worker_network_host(config)
        .map_err(|error| native_error(host_error(error)))?;
    let state = Rc::new(BridgeState::new(Rc::new(RefCell::new(host))));
    let bindings = state.host.borrow().intrinsic_bindings();
    document
        .with_realm_host(|realm| {
            realm.set_state(STATE_KEY, Rc::clone(&state))?;
            realm.set_state(WORKER_BASE_KEY, Rc::new(WorkerBaseUrl(worker_url.to_owned())))?;
            realm.set_poll_hook(Some(poll_worker_network))?;
            realm.register_intrinsic("__chuzzMonotonicNow", 0, monotonic_now)?;
            realm.register_intrinsic("__chuzzTimeOrigin", 0, time_origin)?;
            realm.register_intrinsic("__chuzzBrowserEnvironment", 0, browser_environment)?;
            realm.register_intrinsic("__chuzzBootstrapSource", 1, bootstrap_source)?;
            realm.register_intrinsic("__chuzzWorkerBase", 0, worker_base_url)?;
            install_network_codecs(realm)?;
            for binding in bindings {
                realm.register_intrinsic(binding.name, binding.arity, intrinsic_trampoline)?;
            }
            realm.register_intrinsic("__chuzzChannelsRegisterPump", 1, channels_register_pump)?;
            Ok(())
        })
        .map_err(native_error)?;
    channels::install(document)?;
    crate::page_ekojit_network::install_worker(document).await
}

fn install_network_codecs(realm: &mut RealmHost<'_>) -> Result<(), NativeFailure> {
    realm.register_intrinsic("__chuzzDecodeUtf8", 1, decode_utf8)?;
    realm.register_intrinsic("__chuzzEncodeUtf8", 1, encode_utf8)?;
    realm.register_intrinsic("__chuzzCopyBytes", 1, copy_bytes)?;
    realm.register_intrinsic("__chuzzIsByteBuffer", 1, is_byte_buffer)?;
    realm.register_intrinsic("__chuzzBytesArray", 1, bytes_array)?;
    realm.register_intrinsic("__chuzzAtob", 1, base64_decode)?;
    realm.register_intrinsic("__chuzzBtoa", 1, base64_encode)?;
    Ok(())
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_digit(unit: u16) -> Option<u32> {
    match unit {
        0x41..=0x5a => Some(u32::from(unit - 0x41)),
        0x61..=0x7a => Some(u32::from(unit - 0x61) + 26),
        0x30..=0x39 => Some(u32::from(unit - 0x30) + 52),
        0x2b => Some(62),
        0x2f => Some(63),
        _ => None,
    }
}

/// HTML forgiving-base64 decode for atob: one UTF-16 unit per output byte, or
/// null when the input is not valid base64 (the caller throws).
fn base64_decode(
    _realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let Some(EkojitValue::Utf16(units)) = args.first() else {
        return Err(refused("atob input must be a string"));
    };
    let mut data: Vec<u16> = units
        .iter()
        .copied()
        .filter(|unit| !matches!(unit, 0x09 | 0x0a | 0x0c | 0x0d | 0x20))
        .collect();
    if data.len().is_multiple_of(4) {
        for _ in 0..2 {
            if data.last() == Some(&0x3d) {
                data.pop();
            }
        }
    }
    if data.len() % 4 == 1 {
        return Ok(EkojitValue::Null);
    }
    let mut output = Vec::with_capacity(data.len() / 4 * 3 + 2);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for unit in data {
        let Some(digit) = base64_digit(unit) else {
            return Ok(EkojitValue::Null);
        };
        buffer = (buffer << 6) | digit;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(((buffer >> bits) & 0xff) as u16);
        }
        buffer &= (1 << bits) - 1;
    }
    Ok(EkojitValue::Utf16(output))
}

/// HTML btoa: base64 of a Latin-1 string, or null when a unit is above 0xff.
fn base64_encode(
    _realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let Some(EkojitValue::Utf16(units)) = args.first() else {
        return Err(refused("btoa input must be a string"));
    };
    if units.iter().any(|unit| *unit > 0xff) {
        return Ok(EkojitValue::Null);
    }
    let mut output = Vec::with_capacity(units.len().div_ceil(3) * 4);
    for chunk in units.chunks(3) {
        let a = u32::from(chunk[0]);
        let b = chunk.get(1).map_or(0, |unit| u32::from(*unit));
        let c = chunk.get(2).map_or(0, |unit| u32::from(*unit));
        let triple = (a << 16) | (b << 8) | c;
        output.push(u16::from(BASE64_ALPHABET[(triple >> 18) as usize & 63]));
        output.push(u16::from(BASE64_ALPHABET[(triple >> 12) as usize & 63]));
        output.push(if chunk.len() > 1 {
            u16::from(BASE64_ALPHABET[(triple >> 6) as usize & 63])
        } else {
            0x3d
        });
        output.push(if chunk.len() > 2 {
            u16::from(BASE64_ALPHABET[triple as usize & 63])
        } else {
            0x3d
        });
    }
    Ok(EkojitValue::Utf16(output))
}

fn bootstrap_source(
    _realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let name = match args.first() {
        Some(EkojitValue::Utf16(units)) => String::from_utf16_lossy(units),
        _ => return Ok(EkojitValue::Null),
    };
    let source = crate::page_ekojit_bootstrap::lazy_source(&name)
        .or_else(|| crate::page_ekojit_compat::lazy_source(&name));
    Ok(match source {
        Some(text) => EkojitValue::Utf16(text.encode_utf16().collect()),
        None => EkojitValue::Null,
    })
}

fn worker_base_url(
    realm: &mut RealmHost<'_>,
    _args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    Ok(match realm.state::<WorkerBaseUrl>(WORKER_BASE_KEY) {
        Some(url) => EkojitValue::Utf16(url.0.encode_utf16().collect()),
        None => EkojitValue::Null,
    })
}

fn poll_worker_network(
    realm: &mut RealmHost<'_>,
    waker: Option<&std::task::Waker>,
) -> Result<bool, NativeFailure> {
    let state = bridge_state(realm)?;
    let (changed, webapi_changed) = {
        let mut host = state.host.borrow_mut();
        let network = crate::script_host::network::poll(&mut *host, waker).map_err(host_error)?;
        let webapi = crate::script_host::webapi::poll(&mut *host, waker).map_err(host_error)?;
        (network || webapi, webapi)
    };
    dispatch_callbacks(realm, &state, waker, changed, webapi_changed)
}

fn intrinsic_trampoline(
    realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let name = realm
        .intrinsic_name()
        .ok_or_else(|| refused("intrinsic name is unavailable"))?
        .to_owned();
    let state = bridge_state(realm)?;
    if name == crate::webgpu::native_host::PUT_BYTES_INTRINSIC
        && let Some((EkojitValue::Bytes(bytes), range)) = args.split_first()
        && std::ptr::fn_addr_eq(
            state
                .host
                .borrow()
                .registered_intrinsic(&name)
                .map_err(host_error)?,
            crate::webgpu::native_host::put_bytes_intrinsic as crate::script_host::HostIntrinsic,
        )
    {
        let range = range
            .iter()
            .map(|value| to_chuzz(realm, &state, value))
            .collect::<Result<Vec<_>, _>>()?;
        let result = {
            let host = state.host.borrow();
            crate::webgpu::native_host::stage_upload(&*host, Ok(bytes.as_slice()), &range)
                .map_err(host_error)?
        };
        return to_ekojit(realm, &state, result);
    }
    let args = args
        .iter()
        .map(|value| to_chuzz(realm, &state, value))
        .collect::<Result<Vec<_>, _>>()?;
    let result = state
        .host
        .borrow_mut()
        .invoke_intrinsic(&name, &args)
        .map_err(host_error)?;
    if name == "__chuzzPlatformCall" {
        let value = crate::script_host::to_json(&result).map_err(host_error)?;
        let wire = serde_json::to_string(&value)
            .map_err(|error| refused(&format!("platform result encoding failed: {error}")))?;
        return Ok(EkojitValue::Utf16(wire.encode_utf16().collect()));
    }
    to_ekojit(realm, &state, result)
}

fn poll_hook(
    realm: &mut RealmHost<'_>,
    waker: Option<&std::task::Waker>,
) -> Result<bool, NativeFailure> {
    let state = bridge_state(realm)?;
    let (mut changed, webapi_changed) =
        poll_phase("host.poll", || state.host.borrow_mut().poll_detailed(waker))
            .map_err(host_error)?;
    let worker_changed = poll_phase("worker.events", || {
        crate::page_ekojit_workers::poll_page(realm, waker)
    })?;
    changed |= worker_changed;
    poll_phase("guest.callbacks", || {
        dispatch_callbacks(
            realm,
            &state,
            waker,
            changed,
            webapi_changed || worker_changed,
        )
    })
}

fn dispatch_callbacks(
    realm: &mut RealmHost<'_>,
    state: &Rc<BridgeState>,
    waker: Option<&std::task::Waker>,
    mut changed: bool,
    pump_channels: bool,
) -> Result<bool, NativeFailure> {
    // Native host polling has returned and released its borrow. The retained
    // guest pump drains bounded native queues through the same platform host.
    if pump_channels
        && crate::script_host::webapi::has_pending_channel_work(&*state.host.borrow())
        && let Some(callback) = state.channels_pump.borrow().clone()
    {
        realm.dispatch_callback(&callback, &[])?;
    }
    for _ in 0..256 {
        let invocation = state.callback_queue.borrow_mut().pop_front();
        let Some(invocation) = invocation else { break };
        let args = invocation
            .args
            .into_iter()
            .map(|value| to_ekojit(realm, state, value))
            .collect::<Result<Vec<_>, _>>()?;
        realm.dispatch_callback(&invocation.callback, &args)?;
        changed = true;
    }
    if changed && state.callbacks.borrow().len() > 64 {
        let host = state.host.borrow();
        state
            .callbacks
            .borrow_mut()
            .retain(|_, callback| host.callback_is_live(&callback.host_callback));
    }
    if !state.callback_queue.borrow().is_empty()
        && let Some(waker) = waker
    {
        waker.wake_by_ref();
    }
    Ok(changed)
}

fn channels_register_pump(
    realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let Some(callback) = args.first() else {
        return Err(refused("guest channel pump callback is required"));
    };
    let EkojitValue::Handle(_) = callback else {
        return Err(refused("guest channel pump must be callable"));
    };
    let retained = realm.retain_callback(callback)?;
    let state = bridge_state(realm)?;
    *state.channels_pump.borrow_mut() = Some(retained);
    Ok(EkojitValue::Undefined)
}

fn bridge_state(realm: &RealmHost<'_>) -> Result<Rc<BridgeState>, NativeFailure> {
    realm
        .state(STATE_KEY)
        .ok_or_else(|| refused("page runtime bridge state is unavailable"))
}

fn to_chuzz(
    realm: &mut RealmHost<'_>,
    state: &Rc<BridgeState>,
    value: &EkojitValue,
) -> Result<HostValue, NativeFailure> {
    Ok(match value {
        EkojitValue::Undefined => HostValue::Undefined,
        EkojitValue::Null => HostValue::Null,
        EkojitValue::Boolean(value) => HostValue::Boolean(*value),
        EkojitValue::Number(value) => HostValue::Number(*value),
        EkojitValue::Utf16(units) => HostValue::Utf16(Rc::from(units.as_slice())),
        EkojitValue::Bytes(bytes) => HostValue::Buffer(HostBuffer::new(bytes.clone())),
        EkojitValue::Array(values) => HostValue::Array(
            values
                .iter()
                .map(|value| to_chuzz(realm, state, value))
                .collect::<Result<_, _>>()?,
        ),
        EkojitValue::Record(fields) => {
            let mut result = std::collections::BTreeMap::new();
            for (key, value) in fields {
                let key = String::from_utf16(key)
                    .map_err(|_| refused("record key contains invalid UTF-16"))?;
                result.insert(key, to_chuzz(realm, state, value)?);
            }
            HostValue::Record(result)
        }
        EkojitValue::Handle(handle) => {
            if let Some(object) = realm.opaque_object::<HostObject>(handle)? {
                return Ok(HostValue::Object((*object).clone()));
            }
            // A callable guest function becomes a Chuzz retained callback. The
            // callback only queues native data; it never enters Ekojit.
            match realm.retain_callback(value) {
                Ok(guest_callback) => {
                    let id = handle_id(handle);
                    let existing = {
                        let callbacks = state.callbacks.borrow();
                        if let Some(callback) = callbacks.get(&id)
                            && realm.same_guest_identity(&callback.guest_callback, handle)?
                        {
                            Some(callback.clone())
                        } else {
                            let mut existing = None;
                            for callback in callbacks.values() {
                                if realm.same_guest_identity(&callback.guest_callback, handle)? {
                                    existing = Some(callback.clone());
                                    break;
                                }
                            }
                            existing
                        }
                    };
                    let callback = match existing {
                        Some(callback) => callback,
                        None => {
                            let weak_state = Rc::downgrade(state);
                            let guest_handle = handle.clone();
                            let host_callback = state
                                .host
                                .borrow_mut()
                                .retain_callback(move |_host, args| {
                                    let Some(state) = weak_state.upgrade() else {
                                        return Err(HostError::new(
                                            "InvalidStateError",
                                            "page runtime bridge has been retired",
                                        ));
                                    };
                                    state
                                        .callback_queue
                                        .borrow_mut()
                                        .push_back(QueuedInvocation {
                                            callback: guest_handle.clone(),
                                            args: args
                                                .iter()
                                                .map(clone_host_value)
                                                .collect::<Result<_, _>>()?,
                                        });
                                    Ok(HostValue::Undefined)
                                })
                                .map_err(host_error)?;
                            let callback = RetainedGuestCallback {
                                host_callback,
                                guest_callback: guest_callback.clone(),
                            };
                            state.callbacks.borrow_mut().insert(id, callback.clone());
                            callback
                        }
                    };
                    HostValue::Object(HostObject::new(callback.host_callback))
                }
                Err(_) => {
                    let id = handle_id(handle);
                    let mut objects = state.objects.borrow_mut();
                    if let Some(object) = objects.get(&id).and_then(Weak::upgrade) {
                        return Ok(HostValue::Object(HostObject::from_root(object)));
                    }
                    // Live HostObjects own the handle. The cache only preserves identity.
                    objects.retain(|_, object| object.strong_count() != 0);
                    let object = Rc::new(OpaqueGuestHandle(handle.clone()));
                    objects.insert(id, Rc::downgrade(&object));
                    HostValue::Object(HostObject::from_root(object))
                }
            }
        }
    })
}

fn to_ekojit(
    realm: &mut RealmHost<'_>,
    state: &Rc<BridgeState>,
    value: HostValue,
) -> Result<EkojitValue, NativeFailure> {
    Ok(match value {
        HostValue::Undefined => EkojitValue::Undefined,
        HostValue::Null => EkojitValue::Null,
        HostValue::Boolean(value) => EkojitValue::Boolean(value),
        HostValue::Number(value) => EkojitValue::Number(value),
        HostValue::Utf16(units) => EkojitValue::Utf16(units.as_ref().to_vec()),
        HostValue::String(value) => EkojitValue::Utf16(value.encode_utf16().collect()),
        HostValue::Buffer(buffer) => EkojitValue::Bytes(
            buffer
                .into_bytes()
                .map_err(|_| refused("detached byte buffer"))?,
        ),
        HostValue::Array(values) => EkojitValue::Array(
            values
                .into_iter()
                .map(|value| to_ekojit(realm, state, value))
                .collect::<Result<_, _>>()?,
        ),
        HostValue::Record(fields) => EkojitValue::Record(
            fields
                .into_iter()
                .map(|(key, value)| {
                    Ok((
                        key.encode_utf16().collect(),
                        to_ekojit(realm, state, value)?,
                    ))
                })
                .collect::<Result<_, NativeFailure>>()?,
        ),
        HostValue::Object(object) => {
            if let Some(callback) = object.downcast_ref::<HostCallbackId>() {
                let callbacks = state.callbacks.borrow();
                let retained = callbacks
                    .values()
                    .find(|entry| entry.host_callback.same_callback(callback))
                    .ok_or_else(|| refused("unrecognized host callback"))?;
                EkojitValue::Handle(retained.guest_callback.clone())
            } else if let Some(opaque) = object.downcast_ref::<OpaqueGuestHandle>() {
                EkojitValue::Handle(opaque.0.clone())
            } else {
                EkojitValue::Handle(realm.create_opaque_object(Rc::new(object))?)
            }
        }
    })
}

fn clone_host_value(value: &HostValue) -> Result<HostValue, HostError> {
    Ok(match value {
        HostValue::Undefined => HostValue::Undefined,
        HostValue::Null => HostValue::Null,
        HostValue::Boolean(value) => HostValue::Boolean(*value),
        HostValue::Number(value) => HostValue::Number(*value),
        HostValue::Utf16(value) => HostValue::Utf16(Rc::clone(value)),
        HostValue::String(value) => HostValue::String(Rc::clone(value)),
        HostValue::Buffer(value) => HostValue::Buffer(HostBuffer::new(
            value
                .as_bytes()
                .map_err(|_| HostError::new("InvalidStateError", "callback buffer is detached"))?
                .to_vec(),
        )),
        HostValue::Object(value) => HostValue::Object(value.clone()),
        HostValue::Array(values) => HostValue::Array(
            values
                .iter()
                .map(clone_host_value)
                .collect::<Result<_, _>>()?,
        ),
        HostValue::Record(values) => HostValue::Record(
            values
                .iter()
                .map(|(key, value)| Ok((key.clone(), clone_host_value(value)?)))
                .collect::<Result<_, HostError>>()?,
        ),
    })
}

fn handle_id(handle: &EkojitHandle) -> String {
    // This is a storage key for one retention, not a guest equality test.
    // Callback reuse uses the realm's validated guest identity comparison.
    format!("{handle:?}")
}

fn host_error(error: HostError) -> NativeFailure {
    refused(&format!("{}: {}", error.name, error.message))
}

fn native_error(error: NativeFailure) -> String {
    format!("Ekojit page bridge installation failed: {error:?}")
}

/// The terminal failure of this document's realm, found by asking the realm
/// to open an activation whose operation runs no guest code. Only a terminal
/// native failure refuses it; a deadline window reopens on the next activation.
pub(super) fn terminal_failure(
    document: &mut blitz_script_ekojit::EkojitDocument,
) -> Option<NativeFailure> {
    match document.with_realm_host(|_| Ok(())) {
        Err(failure @ NativeFailure::Terminated(_)) => Some(failure),
        _ => None,
    }
}

fn refused(message: &str) -> NativeFailure {
    NativeFailure::Refused(format!("CHUZZ_EKO_BRIDGE: {message}"))
}

#[cfg(feature = "gui")]
struct IpcHandler(Box<dyn Fn(String)>);

#[cfg(feature = "gui")]
pub(super) fn install_ipc(
    document: &mut blitz_script_ekojit::EkojitDocument,
    handler: Box<dyn Fn(String)>,
) -> Result<(), String> {
    document
        .with_realm_host(|realm| {
            realm.set_state("chuzz.ipc", Rc::new(IpcHandler(handler)))?;
            realm.register_intrinsic("__chuzzIpcPostMessage", 1, ipc_post_message)
        })
        .map_err(native_error)?;
    document
        .eval_source(std::sync::Arc::new(blitz_script_ekojit::PageSource {
            text: std::sync::Arc::from(IZUMO_IPC_SHIM),
            url: std::sync::Arc::from("chuzz:ipc-install"),
        }))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(feature = "gui")]
fn ipc_post_message(
    realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let handler = realm
        .state::<IpcHandler>("chuzz.ipc")
        .ok_or_else(|| refused("IPC handler is unavailable"))?;
    let Some(EkojitValue::Utf16(units)) = args.first() else {
        return Err(refused("IPC message must be a string"));
    };
    let message =
        String::from_utf16(units).map_err(|_| refused("IPC message has invalid UTF-16"))?;
    (handler.0)(message);
    Ok(EkojitValue::Undefined)
}

/// Read host-owned diagnostics without entering the guest, including a terminated
/// realm. The extra record uses the existing runtime-error wire envelope; its
/// message is JSON with an optional, real budget_failure payload.
pub(super) fn host_runtime_errors(
    document: &blitz_script_ekojit::EkojitDocument,
    retained: &std::cell::RefCell<Option<blitz_script::DiagnosticEntry>>,
) -> Vec<blitz_script::DiagnosticEntry> {
    let mut entries = document.runtime_errors();
    let mut retained = retained.borrow_mut();
    if retained.is_none()
        && let Some(failure) = document.native_budget_failure()
    {
        let sequence = entries
            .last()
            .map_or(1, |entry| entry.sequence.saturating_add(1));
        // Share the preceding host diagnostic's ordering boundary. No guest
        // source, entry identity, or timestamp is inferred from the denial.
        let order = entries.last().map_or(0, |entry| entry.order);
        *retained = Some(blitz_script::DiagnosticEntry {
            sequence,
            order,
            level: String::from("error"),
            message: serde_json::json!({
                "budget_failure": {
                    "reason": format!("{:?}", failure.reason),
                    "scope": format!("{:?}", failure.scope),
                    "resource": format!("{:?}", failure.resource),
                    "requested": failure.requested,
                    "remaining": failure.remaining,
                    "first_failure": failure.first_failure,
                }
            })
            .to_string(),
            stack: String::new(),
        });
    }
    if let Some(failure) = retained.as_ref() {
        // Insert exactly one host record into the existing sequence space.
        // Later native records shift by one, so a previously advanced cursor
        // neither replays old errors nor misses errors after the denial.
        for entry in &mut entries {
            if entry.sequence >= failure.sequence {
                entry.sequence = entry.sequence.saturating_add(1);
            }
        }
        entries.push(failure.clone());
        entries.sort_by_key(|entry| entry.sequence);
    }
    entries
}

/// Refresh receipt data outside a guest borrow. The intrinsic reads execution
/// counters directly from its owning realm at the time of the diagnostic call.
pub(super) fn refresh_diagnostics(
    document: &mut blitz_script_ekojit::EkojitDocument,
) -> Result<(), String> {
    let receipts = document
        .native_receipts()
        .iter()
        .map(|receipt| {
            record([
                (
                    "sourceUrl",
                    EkojitValue::Utf16(receipt.source_url.encode_utf16().collect()),
                ),
                (
                    "backend",
                    EkojitValue::Utf16(receipt.backend.encode_utf16().collect()),
                ),
                (
                    "entryAbi",
                    EkojitValue::Utf16(receipt.entry_abi.encode_utf16().collect()),
                ),
                (
                    "nativeEntries",
                    EkojitValue::Number(receipt.native_entries as f64),
                ),
                ("hostCalls", EkojitValue::Number(receipt.host_calls as f64)),
                ("codeBytes", EkojitValue::Number(receipt.code_bytes as f64)),
            ])
        })
        .collect::<Vec<_>>();
    document
        .with_realm_host(|realm| realm.set_state("chuzz.runtime.receipts", Rc::new(receipts)))
        .map_err(|error| format!("Ekojit diagnostics refresh failed: {error:?}"))
}

fn record<const N: usize>(fields: [(&str, EkojitValue); N]) -> EkojitValue {
    EkojitValue::Record(
        fields
            .into_iter()
            .map(|(key, value)| (key.encode_utf16().collect(), value))
            .collect(),
    )
}

fn runtime_diagnostics(
    realm: &mut RealmHost<'_>,
    _args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let (compilations, entries) = realm.native_counts();
    let receipts = realm.state::<Vec<EkojitValue>>("chuzz.runtime.receipts");
    Ok(record([
        (
            "engine",
            EkojitValue::Utf16("ekojit/ps-codegen".encode_utf16().collect()),
        ),
        ("compilations", EkojitValue::Number(compilations as f64)),
        ("nativeEntries", EkojitValue::Number(entries as f64)),
        (
            "receipts",
            EkojitValue::Array(receipts.map_or_else(Vec::new, |value| (*value).clone())),
        ),
    ]))
}

fn browser_environment(
    realm: &mut RealmHost<'_>,
    _args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let state = bridge_state(realm)?;
    let host = state.host.borrow();
    let user_agent = host.net_provider().map_err(host_error)?.user_agent();
    let profile = crate::identity::NavigatorProfile::from_user_agent(user_agent);
    let text = |value: &str| EkojitValue::Utf16(value.encode_utf16().collect());
    let brand_list = |items: &[(String, String)]| {
        EkojitValue::Array(
            items
                .iter()
                .map(|(brand, version)| {
                    record([("brand", text(brand)), ("version", text(version))])
                })
                .collect(),
        )
    };
    Ok(record([
        ("userAgent", text(&profile.user_agent)),
        ("appVersion", text(&profile.app_version)),
        ("appCodeName", text("Mozilla")),
        ("appName", text("Netscape")),
        ("product", text("Gecko")),
        ("productSub", text("20030107")),
        ("vendor", text(profile.vendor)),
        ("vendorSub", text("")),
        ("platform", text(profile.platform)),
        ("language", text(&profile.language)),
        (
            "languages",
            EkojitValue::Array(profile.languages.iter().map(|tag| text(tag)).collect()),
        ),
        (
            "hardwareConcurrency",
            EkojitValue::Number(profile.hardware_concurrency as f64),
        ),
        ("maxTouchPoints", EkojitValue::Number(0.0)),
        ("webdriver", EkojitValue::Boolean(false)),
        ("pdfViewerEnabled", EkojitValue::Boolean(true)),
        // The page has a persistent cookie jar; sign-in flows refuse when this is not true.
        ("cookieEnabled", EkojitValue::Boolean(true)),
        ("onLine", EkojitValue::Boolean(true)),
        (
            "__chuzzUaHints",
            record([
                ("brands", brand_list(&profile.brands)),
                ("fullVersionList", brand_list(&profile.full_version_list)),
                ("platform", text(profile.ua_platform)),
                ("platformVersion", text(profile.platform_version)),
                ("architecture", text(profile.architecture)),
                ("bitness", text(profile.bitness)),
                ("uaFullVersion", text(&profile.ua_full_version)),
            ]),
        ),
    ]))
}

fn decode_utf8(
    _realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let bytes = match args.first() {
        Some(EkojitValue::Bytes(bytes)) => bytes.clone(),
        Some(EkojitValue::Array(values)) => values
            .iter()
            .map(|value| match value {
                EkojitValue::Number(value)
                    if value.is_finite()
                        && *value >= 0.0
                        && *value <= 255.0
                        && value.fract() == 0.0 =>
                {
                    Ok(*value as u8)
                }
                _ => Err(refused("UTF-8 source must contain bytes")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(refused("UTF-8 source must be a byte buffer")),
    };
    Ok(EkojitValue::Utf16(
        String::from_utf8_lossy(&bytes).encode_utf16().collect(),
    ))
}

fn encode_utf8(
    _realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let Some(EkojitValue::Utf16(units)) = args.first() else {
        return Err(refused("UTF-8 input must be a string"));
    };
    let bytes = if units.iter().all(|&unit| unit <= 0x7f) {
        units.iter().map(|&unit| unit as u8).collect()
    } else {
        String::from_utf16_lossy(units).into_bytes()
    };
    Ok(EkojitValue::Bytes(bytes))
}
fn copy_bytes(
    _realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    match args.first() {
        Some(EkojitValue::Bytes(bytes)) => Ok(EkojitValue::Bytes(bytes.clone())),
        Some(EkojitValue::Array(values)) => values
            .iter()
            .map(|value| match value {
                EkojitValue::Number(value)
                    if value.is_finite()
                        && *value >= 0.0
                        && *value <= 255.0
                        && value.fract() == 0.0 =>
                {
                    Ok(*value as u8)
                }
                _ => Err(refused("byte array contains a non-byte")),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(EkojitValue::Bytes),
        _ => Err(refused("byte buffer required")),
    }
}
fn is_byte_buffer(
    _realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    Ok(EkojitValue::Boolean(matches!(
        args.first(),
        Some(EkojitValue::Bytes(_))
    )))
}
fn bytes_array(
    realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let EkojitValue::Bytes(bytes) = copy_bytes(realm, args)? else {
        unreachable!()
    };
    Ok(EkojitValue::Array(
        bytes
            .into_iter()
            .map(|byte| EkojitValue::Number(f64::from(byte)))
            .collect(),
    ))
}

fn monotonic_now(
    realm: &mut RealmHost<'_>,
    _args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    Ok(EkojitValue::Number(
        bridge_state(realm)?.started.elapsed().as_secs_f64() * 1000.0,
    ))
}
/// `__chuzzProfileMark(name, startMs, endMs)`: performance.mark (start == end)
/// or performance.measure into the CHUZZ_PROFILE trace. Installed only then.
fn profile_mark(
    realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let number = |index: usize| match args.get(index) {
        Some(EkojitValue::Number(value)) => *value,
        _ => 0.0,
    };
    let name = match args.first() {
        Some(EkojitValue::Utf16(text)) => String::from_utf16_lossy(text),
        _ => String::from("mark"),
    };
    crate::profile::span_ms(
        crate::profile::Kind::Mark,
        &name,
        bridge_state(realm)?.started,
        number(1),
        number(2),
    );
    Ok(EkojitValue::Undefined)
}

fn time_origin(
    realm: &mut RealmHost<'_>,
    _args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    Ok(EkojitValue::Number(bridge_state(realm)?.time_origin_ms))
}

/// `__chuzzResourceTimings()`: network loads completed since the last call,
/// oldest first, on the `performance.now()` clock. Entries hold no cookies,
/// headers or request bodies.
fn resource_timings(
    realm: &mut RealmHost<'_>,
    _args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let state = bridge_state(realm)?;
    let records = state
        .host
        .borrow()
        .take_resource_records()
        .map_err(host_error)?;
    let millis =
        |at: std::time::Instant| at.saturating_duration_since(state.started).as_secs_f64() * 1000.0;
    let text = |value: &str| EkojitValue::Utf16(value.encode_utf16().collect());
    Ok(EkojitValue::Array(
        records
            .iter()
            .map(|entry| {
                record([
                    ("name", text(&entry.name)),
                    ("initiatorType", text(entry.initiator)),
                    // The transport does not report the negotiated protocol.
                    ("nextHopProtocol", text("")),
                    ("startTime", EkojitValue::Number(millis(entry.start))),
                    ("responseEnd", EkojitValue::Number(millis(entry.end))),
                    ("size", EkojitValue::Number(entry.body_bytes as f64)),
                ])
            })
            .collect(),
    ))
}

fn cookie_get(
    realm: &mut RealmHost<'_>,
    _args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let state = bridge_state(realm)?;
    let network = state.host.borrow().script_network().map_err(host_error)?;
    Ok(EkojitValue::Utf16(
        network.cookie_get().encode_utf16().collect(),
    ))
}
fn cookie_set(
    realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let assignment = match args.first() {
        Some(EkojitValue::Utf16(value)) => String::from_utf16_lossy(value),
        _ => return Err(refused("cookie assignment must be a string")),
    };
    let state = bridge_state(realm)?;
    let network = state.host.borrow().script_network().map_err(host_error)?;
    network
        .cookie_set(&assignment)
        .map_err(|error| refused(&error.to_string()))?;
    Ok(EkojitValue::Undefined)
}

// ICU data supplies locale digits, signs and grouping rather than a locale table in JS.
fn format_decimal(
    _realm: &mut RealmHost<'_>,
    args: &[EkojitValue],
) -> Result<EkojitValue, NativeFailure> {
    let Some(EkojitValue::Utf16(locale)) = args.first() else {
        return Err(refused("number locale must be a string"));
    };
    let Some(EkojitValue::Utf16(number)) = args.get(1) else {
        return Err(refused("decimal input must be a string"));
    };
    fn decode_ascii_or_utf16<'a>(
        units: &[u16],
        buf: &'a mut [u8; 64],
    ) -> Option<std::borrow::Cow<'a, str>> {
        if units.len() <= buf.len() && units.iter().all(|&u| u <= 0x7f) {
            for (dst, &src) in buf.iter_mut().zip(units) {
                *dst = src as u8;
            }
            return std::str::from_utf8(&buf[..units.len()])
                .ok()
                .map(std::borrow::Cow::Borrowed);
        }
        String::from_utf16(units).ok().map(std::borrow::Cow::Owned)
    }
    let mut locale_buf = [0u8; 64];
    let locale_text =
        decode_ascii_or_utf16(locale, &mut locale_buf).ok_or_else(|| refused("invalid locale UTF-16"))?;
    let mut number_buf = [0u8; 64];
    let number_text = decode_ascii_or_utf16(number, &mut number_buf)
        .ok_or_else(|| refused("invalid decimal UTF-16"))?;
    let decimal: icu_decimal::input::Decimal = number_text
        .parse()
        .map_err(|_| refused("invalid finite decimal"))?;
    thread_local! {
        static DECIMAL_FORMATTERS: std::cell::RefCell<
            std::collections::HashMap<String, icu_decimal::DecimalFormatter>,
        > = std::cell::RefCell::new(std::collections::HashMap::new());
    }
    let formatted = DECIMAL_FORMATTERS.with(|cache| -> Result<String, NativeFailure> {
        let mut cache = cache.borrow_mut();
        if let Some(formatter) = cache.get(locale_text.as_ref()) {
            return Ok(formatter.format_to_string(&decimal));
        }
        let parsed: icu_locale::Locale = locale_text
            .parse()
            .map_err(|_| refused("invalid number locale"))?;
        let formatter = icu_decimal::DecimalFormatter::try_new(parsed.into(), Default::default())
            .map_err(|_| refused("number locale data unavailable"))?;
        let text = formatter.format_to_string(&decimal);
        if cache.len() >= 16 {
            cache.clear();
        }
        cache.insert(locale_text.into_owned(), formatter);
        Ok(text)
    })?;
    Ok(EkojitValue::Utf16(formatted.encode_utf16().collect()))
}
