//! Dedicated Worker realms for the public page runtime.
//!
//! A worker is a standalone `Guest` realm driven synchronously by the owning
//! page's poll loop: script fetch, `importScripts`, synchronous network and
//! message pump live here, and messages cross as structured-clone wire strings
//! through a shared queue.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::task::Waker;

use blitz_dom::{BaseDocument, DocumentConfig};
use blitz_script::TypedNativeGuest;
use blitz_script::native::{
    Error as GuestError, Guest, HostJob, NativeStorageBridge, Result as GuestResult, RuntimeBridge,
    Value as GuestValue,
};

use crate::identity::NavigatorProfile;
use crate::net_bridge::{NetReply, NetRequest, NetworkHost, PageWake};

const WORKER_SHIM: &str = include_str!("js/worker_shim.js");

#[derive(Default)]
pub(crate) struct WorkerShared {
    pub to_worker: VecDeque<String>,
    pub to_page: VecDeque<String>,
}

struct WorkerTimer {
    callback: GuestValue,
    args: Vec<GuestValue>,
    repeat: bool,
    interval_ns: u64,
    deadline_ns: u64,
}

pub(crate) struct WorkerRealmBridge {
    shared: Rc<RefCell<WorkerShared>>,
    network: NetworkHost,
    wake: PageWake,
    platform_realm: Arc<crate::webapi::Realm>,
    worker_url: String,
    global: Option<GuestValue>,
    pump: Option<GuestValue>,
    timers: BTreeMap<u64, WorkerTimer>,
    next_timer_id: u64,
}

impl WorkerRealmBridge {
    fn schedule_timer(
        &mut self,
        arguments: Vec<GuestValue>,
        repeat: bool,
    ) -> GuestResult<GuestValue> {
        let Some(callback) = arguments.first().cloned() else {
            return Err(GuestError::type_error("timer callback is required"));
        };
        if !matches!(
            callback.kind().as_str(),
            "Function" | "Native" | "BoundFunction"
        ) {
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
        self.next_timer_id = id.wrapping_add(1).max(1);
        let args = if arguments.len() > 2 {
            arguments[2..].to_vec()
        } else {
            Vec::new()
        };
        self.timers.insert(
            id,
            WorkerTimer {
                callback,
                args,
                repeat,
                interval_ns,
                deadline_ns: nagoya::now_ns().saturating_add(interval_ns),
            },
        );
        Ok(GuestValue::number(id as f64))
    }
}

fn bad_request(message: &str) -> GuestError {
    GuestError::type_error(message)
}

fn origin_of(url: &str) -> String {
    url::Url::parse(url)
        .map(|parsed| parsed.origin().ascii_serialization())
        .unwrap_or_else(|_| String::from("null"))
}

pub(crate) fn build_guest_navigator(user_agent: &str, is_worker: bool) -> GuestValue {
    let profile = NavigatorProfile::from_user_agent(user_agent);
    let navigator = GuestValue::object(if is_worker {
        "WorkerNavigator"
    } else {
        "Navigator"
    });
    navigator.put("userAgent", GuestValue::string(&profile.user_agent));
    navigator.put("appVersion", GuestValue::string(&profile.app_version));
    navigator.put("appCodeName", GuestValue::string("Mozilla"));
    navigator.put("appName", GuestValue::string("Netscape"));
    navigator.put("product", GuestValue::string("Gecko"));
    navigator.put("vendor", GuestValue::string(profile.vendor));
    navigator.put("platform", GuestValue::string(profile.platform));
    navigator.put("language", GuestValue::string(&profile.language));
    navigator.put(
        "languages",
        GuestValue::array(profile.languages.iter().map(GuestValue::string).collect()),
    );
    navigator.put(
        "hardwareConcurrency",
        GuestValue::number(profile.hardware_concurrency as f64),
    );
    navigator.put("onLine", GuestValue::Bool(true));
    navigator.put("webdriver", GuestValue::Bool(false));
    if !is_worker {
        navigator.put("productSub", GuestValue::string("20030107"));
        navigator.put("vendorSub", GuestValue::string(""));
        navigator.put("maxTouchPoints", GuestValue::number(0.0));
        navigator.put("pdfViewerEnabled", GuestValue::Bool(true));
        navigator.put("cookieEnabled", GuestValue::Bool(true));
    }
    let hints = GuestValue::object("Object");
    hints.put(
        "brands",
        GuestValue::array(
            profile
                .brands
                .iter()
                .map(|(brand, version)| {
                    let item = GuestValue::object("Object");
                    item.put("brand", GuestValue::string(brand));
                    item.put("version", GuestValue::string(version));
                    item
                })
                .collect(),
        ),
    );
    hints.put(
        "fullVersionList",
        GuestValue::array(
            profile
                .full_version_list
                .iter()
                .map(|(brand, version)| {
                    let item = GuestValue::object("Object");
                    item.put("brand", GuestValue::string(brand));
                    item.put("version", GuestValue::string(version));
                    item
                })
                .collect(),
        ),
    );
    hints.put("platform", GuestValue::string(profile.ua_platform));
    hints.put(
        "platformVersion",
        GuestValue::string(profile.platform_version),
    );
    hints.put("architecture", GuestValue::string(profile.architecture));
    hints.put("bitness", GuestValue::string(profile.bitness));
    hints.put(
        "uaFullVersion",
        GuestValue::string(&profile.ua_full_version),
    );
    navigator.put("__chuzzUaHints", hints);
    navigator
}

impl RuntimeBridge for WorkerRealmBridge {
    fn install(&mut self, global: &GuestValue) -> GuestResult<()> {
        self.global = Some(global.clone());
        for name in [
            "__chuzzWorkerPost",
            "__chuzzWorkerRegisterPump",
            "__chuzzWorkerRead",
            "__chuzzWorkerNetSync",
            "__chuzzWorkerRandom",
            "__chuzzWorkerPlatformCall",
            "WorkerTimer.setTimeout",
            "WorkerTimer.setInterval",
            "WorkerTimer.clearTimeout",
            "WorkerTimer.clearInterval",
        ] {
            global.put(name, GuestValue::native(name));
        }
        global.put("setTimeout", GuestValue::native("WorkerTimer.setTimeout"));
        global.put("setInterval", GuestValue::native("WorkerTimer.setInterval"));
        global.put(
            "clearTimeout",
            GuestValue::native("WorkerTimer.clearTimeout"),
        );
        global.put(
            "clearInterval",
            GuestValue::native("WorkerTimer.clearInterval"),
        );
        let navigator = build_guest_navigator(self.network.net.user_agent(), true);
        global.put("navigator", navigator);
        let location = GuestValue::object("WorkerLocation");
        location.put("href", GuestValue::string(&self.worker_url));
        location.put("origin", GuestValue::string(origin_of(&self.worker_url)));
        global.put("location", location);
        Ok(())
    }

    fn call(
        &mut self,
        _document: &mut BaseDocument,
        name: &str,
        _this: GuestValue,
        arguments: Vec<GuestValue>,
        _construct: bool,
    ) -> GuestResult<Option<GuestValue>> {
        match name {
            "__chuzzWorkerPost" => {
                let wire = arguments.first().map(GuestValue::text).unwrap_or_default();
                self.shared.borrow_mut().to_page.push_back(wire);
                self.wake.wake();
                Ok(Some(GuestValue::Undefined))
            }
            "__chuzzWorkerRegisterPump" => {
                let callback = arguments.first().cloned().unwrap_or(GuestValue::Undefined);
                if !matches!(
                    callback.kind().as_str(),
                    "Function" | "Native" | "BoundFunction"
                ) {
                    return Err(GuestError::type_error(
                        "worker pump callback must be callable",
                    ));
                }
                self.pump = Some(callback);
                Ok(Some(GuestValue::Undefined))
            }
            "__chuzzWorkerRead" => {
                let mut shared = self.shared.borrow_mut();
                let wires: Vec<serde_json::Value> = shared
                    .to_worker
                    .drain(..)
                    .map(serde_json::Value::String)
                    .collect();
                let encoded = serde_json::to_string(&wires).unwrap_or_else(|_| String::from("[]"));
                Ok(Some(GuestValue::string(&encoded)))
            }
            "__chuzzWorkerNetSync" => {
                let raw = arguments.first().map(GuestValue::text).unwrap_or_default();
                let request = parse_net_request(&raw).map_err(|error| bad_request(&error))?;
                let reply = perform_blocking(self.network.clone(), request);
                let encoded = serde_json::to_string(&encode_reply(reply))
                    .unwrap_or_else(|_| String::from("{\"ok\":false,\"error\":\"encode failed\"}"));
                Ok(Some(GuestValue::string(&encoded)))
            }
            "__chuzzWorkerRandom" => {
                let count = arguments
                    .first()
                    .map(GuestValue::number_value)
                    .unwrap_or(0.0)
                    .clamp(0.0, 65_536.0) as usize;
                let mut bytes = vec![0u8; count];
                let provider = rustls::crypto::CryptoProvider::get_default().ok_or_else(|| {
                    GuestError::new("NotSupportedError", "CSPRNG provider is unavailable")
                })?;
                provider
                    .secure_random
                    .fill(&mut bytes)
                    .map_err(|_| GuestError::new("OperationError", "CSPRNG fill failed"))?;
                Ok(Some(GuestValue::array(
                    bytes
                        .into_iter()
                        .map(|byte| GuestValue::number(f64::from(byte)))
                        .collect(),
                )))
            }
            "__chuzzWorkerPlatformCall" => {
                let raw = arguments.first().map(GuestValue::text).unwrap_or_default();
                let reply = crate::webapi::worker_platform_call(&self.platform_realm, &raw)
                    .map_err(GuestError::type_error)?;
                Ok(Some(GuestValue::string(&reply)))
            }
            "WorkerTimer.setTimeout" => self.schedule_timer(arguments, false).map(Some),
            "WorkerTimer.setInterval" => self.schedule_timer(arguments, true).map(Some),
            "WorkerTimer.clearTimeout" | "WorkerTimer.clearInterval" => {
                if let Some(id) = arguments.first().map(GuestValue::number_value)
                    && id.is_finite()
                    && id >= 0.0
                {
                    self.timers.remove(&(id as u64));
                }
                Ok(Some(GuestValue::Undefined))
            }
            _ => Ok(None),
        }
    }

    fn poll(
        &mut self,
        _document: &mut BaseDocument,
        _waker: Option<&Waker>,
        run_timers: bool,
    ) -> GuestResult<Vec<HostJob>> {
        let mut jobs = Vec::new();
        if run_timers {
            let now = nagoya::now_ns();
            let due: Vec<u64> = self
                .timers
                .iter()
                .filter(|(_, timer)| timer.deadline_ns <= now)
                .map(|(id, _)| *id)
                .collect();
            let this = self.global.clone().unwrap_or(GuestValue::Undefined);
            for id in due {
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
        self.timers
            .values()
            .any(|timer| timer.deadline_ns <= nagoya::now_ns())
            || !self.shared.borrow().to_worker.is_empty()
    }
}

impl NativeStorageBridge for WorkerRealmBridge {
    fn storage_get(&mut self, _key: &str) -> GuestResult<Option<GuestValue>> {
        Err(GuestError::new(
            "SecurityError",
            "storage is unavailable in WorkerGlobalScope",
        ))
    }

    fn storage_set(&mut self, _key: &str, _value: GuestValue) -> GuestResult<()> {
        Err(GuestError::new(
            "SecurityError",
            "storage is unavailable in WorkerGlobalScope",
        ))
    }

    fn storage_remove(&mut self, _key: &str) -> GuestResult<()> {
        Err(GuestError::new(
            "SecurityError",
            "storage is unavailable in WorkerGlobalScope",
        ))
    }

    fn storage_clear(&mut self) -> GuestResult<()> {
        Err(GuestError::new(
            "SecurityError",
            "storage is unavailable in WorkerGlobalScope",
        ))
    }
}

pub(crate) fn parse_net_request(raw: &str) -> Result<NetRequest, String> {
    use base64::Engine as _;
    let request: serde_json::Value =
        serde_json::from_str(raw).map_err(|_| String::from("network request is not valid JSON"))?;
    let url = request
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let method = request
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("GET")
        .to_owned();
    let mut headers = Vec::new();
    if let Some(list) = request.get("headers").and_then(|v| v.as_array()) {
        for pair in list {
            if let Some(items) = pair.as_array()
                && items.len() >= 2
            {
                headers.push((
                    items[0].as_str().unwrap_or("").to_owned(),
                    items[1].as_str().unwrap_or("").to_owned(),
                ));
            }
        }
    }
    let body = request
        .get("bodyBase64")
        .and_then(|v| v.as_str())
        .filter(|text| !text.is_empty())
        .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok());
    let credentials = request
        .get("credentials")
        .and_then(|v| v.as_str())
        .unwrap_or("include")
        .to_owned();
    let no_cors = match request.get("noCors").and_then(|v| v.as_str()) {
        Some("script") => Some("script"),
        Some("worker") => Some("worker"),
        Some("image") => Some("image"),
        Some("style") => Some("style"),
        _ => None,
    };
    let initiator = if no_cors.is_some() {
        None
    } else {
        match request.get("initiator").and_then(|v| v.as_str()) {
            Some("fetch") => Some("fetch"),
            Some("beacon") => Some("beacon"),
            Some("xmlhttprequest") => Some("xmlhttprequest"),
            _ => Some("xmlhttprequest"),
        }
    };
    Ok(NetRequest {
        id: 0,
        url,
        method,
        headers,
        body,
        credentials,
        no_cors_destination: no_cors,
        initiator,
    })
}

pub(crate) fn encode_reply(reply: Result<NetReply, String>) -> serde_json::Value {
    use base64::Engine as _;
    match reply {
        Ok(reply) => serde_json::json!({
            "ok": true,
            "status": reply.status,
            "statusText": reply.status_text,
            "url": reply.url.as_str(),
            "redirected": reply.redirected,
            "headers": reply.headers.iter().map(|(k, v)| serde_json::json!([k, v])).collect::<Vec<_>>(),
            "body": reply.body,
            "bytesBase64": base64::engine::general_purpose::STANDARD.encode(&reply.bytes),
        }),
        Err(error) => serde_json::json!({ "ok": false, "error": error }),
    }
}

/// Run a host network request on the nagoya background pool and wait on a
/// dedicated signal so synchronous worker/XHR calls use nagoya concurrency only.
pub(crate) fn perform_blocking(
    network: NetworkHost,
    request: NetRequest,
) -> Result<NetReply, String> {
    let task = nagoya::spawn(async move {
        network
            .perform(request)
            .await
            .map_err(|error| error.to_string())
    });
    nagoya::block_on(task).unwrap_or_else(|| Err(String::from("network task was cancelled")))
}

pub(crate) struct WorkerRealm {
    guest: Guest<WorkerRealmBridge>,
    document: BaseDocument,
    shared: Rc<RefCell<WorkerShared>>,
}

impl WorkerRealm {
    pub(crate) fn create(
        url: &str,
        network: NetworkHost,
        base: Option<url::Url>,
        wake: PageWake,
        shared: Rc<RefCell<WorkerShared>>,
    ) -> Result<Self, String> {
        let parsed = url::Url::options()
            .base_url(base.as_ref())
            .parse(url)
            .map_err(|error| format!("worker url is invalid: {error}"))?;
        let script_url = parsed.to_string();
        let reply = perform_blocking(
            network.clone(),
            NetRequest {
                id: 0,
                url: script_url.clone(),
                method: String::from("GET"),
                headers: Vec::new(),
                body: None,
                credentials: String::from("include"),
                no_cors_destination: Some("worker"),
                initiator: None,
            },
        )
        .map_err(|error| format!("worker script fetch failed: {error}"))?;
        if !(200..300).contains(&reply.status) {
            return Err(format!(
                "worker script request returned status {}",
                reply.status
            ));
        }
        let source = String::from_utf8_lossy(&reply.bytes).to_string();
        let platform_realm = crate::webapi::new_worker_realm(&parsed, wake.clone())
            .map_err(|error| format!("worker platform realm failed: {error}"))?;
        let bridge = WorkerRealmBridge {
            shared: Rc::clone(&shared),
            network,
            wake,
            platform_realm,
            worker_url: script_url.clone(),
            global: None,
            pump: None,
            timers: BTreeMap::new(),
            next_timer_id: 1,
        };
        let mut guest = Guest::new(bridge);
        guest
            .bridge
            .install(&guest.global)
            .map_err(|error| format!("worker host install failed: {error}"))?;
        let mut document = BaseDocument::new(DocumentConfig::default());
        guest
            .evaluate(&mut document, WORKER_SHIM)
            .map_err(|error| format!("worker shim failed: {error}"))?;
        let base_literal =
            serde_json::to_string(&script_url).unwrap_or_else(|_| String::from("\"\""));
        guest
            .evaluate(
                &mut document,
                &format!("globalThis.__chuzzWorkerBase = {base_literal};"),
            )
            .map_err(|error| format!("worker base failed: {error}"))?;
        guest
            .evaluate(&mut document, &source)
            .map_err(|error| format!("worker script failed: {error}"))?;
        let _ = TypedNativeGuest::poll_for_settle(&mut guest, &mut document, None, true);
        Ok(Self {
            guest,
            document,
            shared,
        })
    }

    pub(crate) fn pending(&self) -> bool {
        !self.guest.bridge.timers.is_empty()
            || self.guest.bridge.has_pending_jobs()
            || crate::webapi::worker_port_ready(&self.guest.bridge.platform_realm)
            || !self.shared.borrow().to_worker.is_empty()
            || !self.shared.borrow().to_page.is_empty()
    }

    pub(crate) fn pump(&mut self) {
        let port_input = crate::webapi::worker_port_ready(&self.guest.bridge.platform_realm);
        let has_input = port_input || !self.shared.borrow().to_worker.is_empty();
        let has_timer = self.guest.bridge.has_pending_jobs();
        if has_input || has_timer {
            let pump = self.guest.bridge.pump.clone();
            let global = self
                .guest
                .bridge
                .global
                .clone()
                .unwrap_or(GuestValue::Undefined);
            if let Some(pump) = pump {
                let _ = self
                    .guest
                    .call(&mut self.document, pump, global, Vec::new(), false);
            }
        }
        let _ = TypedNativeGuest::poll_for_settle(&mut self.guest, &mut self.document, None, true);
    }
}

pub(crate) struct PageWorker {
    pub url: String,
    pub shared: Rc<RefCell<WorkerShared>>,
    pub wake: PageWake,
    pub realm: Option<WorkerRealm>,
    pub error: Option<String>,
}

impl PageWorker {
    pub(crate) fn new(url: String, shared: Rc<RefCell<WorkerShared>>, wake: PageWake) -> Self {
        Self {
            url,
            shared,
            wake,
            realm: None,
            error: None,
        }
    }

    pub(crate) fn has_pending_work(&self) -> bool {
        if self.realm.is_none() && self.error.is_none() {
            return true;
        }
        if self.realm.as_ref().is_some_and(WorkerRealm::pending) {
            return true;
        }
        let shared = self.shared.borrow();
        !shared.to_worker.is_empty() || !shared.to_page.is_empty()
    }
}
