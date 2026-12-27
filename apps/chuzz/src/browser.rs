use crate::page_document::PageEngine;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use crate::internal_pages::{error_html, source_html};
use blitz_dom::{Document as _, DocumentConfig, NodeId};
use blitz_html::HtmlProvider;
use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_traits::net::{Request, Url};
use blitz_traits::shell::{ClipboardError, FileDialogFilter, ShellProvider};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::decode::{decode_body, decode_owned_body};
use crate::document_loader::NetProvider;
use crate::nav::{NEW_TAB_URL, display_title, request_from_input};
use crate::tab_records::{DocumentGeneration, Residency, TabId, TabRegistry};
#[path = "tab_lifecycle.rs"]
mod lifecycle;
use lifecycle::{LifecycleMessage, TabLife, TabPhase};

/// The document an empty tab shows.
///
/// Transparent on purpose. It used to hardcode `background:#0f1622`, a navy
/// that no theme could reach — chuzz derives every surface from
/// `--az-surface`, which the user changes with the surface wheel, so a blank
/// tab stayed blue whatever they picked. The shell paints `.page` with the
/// themed surface and this lets it through.
const BLANK_HTML: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title></title></head><body style="margin:0;background:transparent"></body></html>"#;

const EMPTY_HTML: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>Empty response</title></head><body style="margin:0;background:#f6f6f7;color:#16181d"><h1>Empty response</h1><p>The server returned no content.</p></body></html>"#;

pub type ChuzzAppHandle = izumo::AppHandle;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendTab {
    #[serde(skip_serializing_if = "Option::is_none")]
    engine: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_error: Option<String>,
    id: u64,
    title: String,
    url: String,
    status: &'static str,
    can_go_back: bool,
    can_go_forward: bool,
    residency: Residency,
    lifecycle: TabPhase,
    lifecycle_reason: &'static str,
    visible: bool,
    preview_available: bool,
    runtime_released: bool,
    preview_age_ms: Option<u64>,
    consecutive_document_failures: u32,
    recovery_degraded: bool,
}

#[derive(Clone, Serialize)]
pub struct PanelSections {
    page: bool,
    history: bool,
    network: bool,
    console: bool,
    /// The verbose stream: every fetch, script, module and mount, as it
    /// happens. Open by default, because the reason it exists is that nobody
    /// knew to go looking for the information it carries.
    debugging: bool,
}

#[derive(Clone, Serialize)]
pub struct PanelState {
    collapsed: bool,
    sections: PanelSections,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusReadout {
    status: &'static str,
    url: String,
    tab_count: usize,
    node_count: usize,
    transferred: &'static str,
    sleeping_bytes: usize,
    sleeping_warning: bool,
    live_page_count: usize,
    memory_data_bytes: usize,
    memory_exec_bytes: usize,
    memory_pres_bytes: usize,
}

#[cfg(target_os = "macos")]
fn process_phys_footprint_bytes() -> usize {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V4,
            (&mut info as *mut libc::rusage_info_v4).cast(),
        ) == 0
    };
    if ok {
        info.ri_phys_footprint as usize
    } else {
        0
    }
}

#[cfg(not(target_os = "macos"))]
fn process_phys_footprint_bytes() -> usize {
    0
}

fn page_memory_breakdown_bytes() -> (usize, usize, usize) {
    #[cfg(all(feature = "javascript", feature = "ekojit"))]
    let (data, exec) = blitz_script_ekojit::process_memory_breakdown();
    #[cfg(not(all(feature = "javascript", feature = "ekojit")))]
    let (data, exec) = (0usize, 0usize);
    let total = process_phys_footprint_bytes();
    let pres = total.saturating_sub(data.saturating_add(exec));
    (data, exec, pres)
}

struct MountedPage {
    owner_document_id: u64,
    mount_node_id: u64,
    #[cfg_attr(not(unix), allow(dead_code))]
    viewport_node_id: Option<u64>,
    document_id: u64,
    #[cfg_attr(not(unix), allow(dead_code))]
    script: bool,
    page_signal: blitz_traits::net::AbortSignal,
}

const DOCUMENT_RECOVERY_FAILURE_LIMIT: u32 = 3;

struct TabState {
    engine: PageEngine,
    script_ms: Option<f64>,
    script_error: Option<String>,
    id: u64,
    mounted_generation: u64,
    mounted: Option<MountedPage>,
    history: Vec<Request>,
    pending_navigation: Option<Request>,
    current: usize,
    title: String,
    loading: bool,
    /// How the last completed load went. `loading` wins over it while a load
    /// is in flight, so the previous page's outcome never shows against the
    /// new one's address.
    outcome: PageOutcome,
    consecutive_document_failures: u32,
    generation: u64,
    life: TabLife,
    fetch_task: Option<nagoya::JoinHandle<()>>,
    stop_pending_scripts: bool,
}

impl TabState {
    fn recovery_degraded(&self) -> bool {
        self.consecutive_document_failures >= DOCUMENT_RECOVERY_FAILURE_LIMIT
    }

    fn record_document_result(&mut self, successful: bool) -> bool {
        let was_degraded = self.recovery_degraded();
        self.consecutive_document_failures = if successful {
            0
        } else {
            self.consecutive_document_failures
                .saturating_add(1)
                .min(DOCUMENT_RECOVERY_FAILURE_LIMIT)
        };
        !was_degraded && self.recovery_degraded()
    }

    fn request(&self) -> &Request {
        self.pending_navigation
            .as_ref()
            .unwrap_or(&self.history[self.current])
    }

    fn snapshot(&self) -> FrontendTab {
        FrontendTab {
            engine: cfg!(feature = "v8").then(|| self.engine.label()),
            script_ms: self.script_ms,
            script_error: self.script_error.clone(),
            id: self.id,
            title: display_title(&self.title, &self.request().url),
            url: self.request().url.to_string(),
            status: if self.loading {
                "loading"
            } else {
                self.outcome.name()
            },

            can_go_back: self.current > 0,
            can_go_forward: self.current + 1 < self.history.len(),
            residency: match self.life.phase {
                TabPhase::Sleeping | TabPhase::RestoreFailed => Residency::Sleeping,
                TabPhase::Discarding | TabPhase::Freezing => Residency::Discarding,
                TabPhase::Waking => Residency::Waking,
                _ if self.loading => Residency::Loading,
                _ if self.mounted.is_some() => Residency::Live,
                _ => Residency::Dormant,
            },
            lifecycle: self.life.phase,
            lifecycle_reason: self.life.reason,
            consecutive_document_failures: self.consecutive_document_failures,
            recovery_degraded: self.recovery_degraded(),
            visible: self.life.visible,
            preview_available: self.life.preview.is_some(),
            preview_age_ms: self
                .life
                .preview
                .as_ref()
                .map(|paint| nagoya::now_ns().saturating_sub(paint.captured_at_ns) / 1_000_000),
            runtime_released: matches!(
                self.life.phase,
                TabPhase::Sleeping | TabPhase::RestoreFailed
            ) && self.mounted.is_none()
                && self.life.release.is_none(),
        }
    }
}

/// One line in the debugging panel.
///
/// The browser already said most of this on stderr, where nobody watching the
/// window could see it. A page that renders and then does nothing is almost
/// always a script or a module that never arrived, and that fact existed only
/// in a terminal the person looking at the blank page did not have open.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugEntry {
    /// Monotonic, so the window can ask for everything after what it has
    /// rather than re-reading the buffer and guessing what is new.
    seq: u64,
    /// `info`, `warn` or `error`. Drives the colour and nothing else.
    level: &'static str,
    /// Which part of the browser said it: `net`, `page`, `script`.
    source: &'static str,
    message: String,
}

/// The last [`DEBUG_LOG_CAPACITY`] things the browser did.
///
/// A ring rather than a growing list: this records every subresource of every
/// page for the life of the process, and a browser that leaks a line per
/// request is a browser that eventually stops.
struct DebugLog {
    next_seq: u64,
    entries: VecDeque<DebugEntry>,
}

const DEBUG_LOG_CAPACITY: usize = 500;

impl DebugLog {
    fn push(&mut self, level: &'static str, source: &'static str, message: String) -> DebugEntry {
        let entry = DebugEntry {
            seq: self.next_seq,
            level,
            source,
            message,
        };
        self.next_seq += 1;
        if self.entries.len() == DEBUG_LOG_CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(entry.clone());
        entry
    }

    /// Everything the caller has not seen. `since` is the last `seq` it holds.
    fn since(&self, since: Option<u64>) -> Vec<DebugEntry> {
        match since {
            Some(seq) => self
                .entries
                .iter()
                .filter(|entry| entry.seq > seq)
                .cloned()
                .collect(),
            None => self.entries.iter().cloned().collect(),
        }
    }
}

struct BrowserState {
    tabs: Vec<TabState>,
    records: TabRegistry,
    active: u64,
    next_tab_id: u64,
    panel: PanelState,
    allow_uncompressed_origins: std::collections::HashSet<String>,
}

struct PageBundle {
    net: Arc<NetProvider>,
    tab_id: u64,
    generation: u64,
    resolved_url: String,
    source: PageSource,
    outcome: PageOutcome,
    navigation_loaded: bool,
}

/// How a load went, in the five states the tab indicator can show.
///
/// Ordered by severity so a page with more than one thing wrong reports the
/// worst of them. Deliberately not a boolean pair: "loaded" and "loaded with
/// something missing" are the states a person actually wants to tell apart at
/// a glance, and a browser that only says loading/not-loading makes a page
/// whose scripts all 404'd look exactly like one that worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PageOutcome {
    /// Nothing has been asked for. `about:blank`, a new tab.
    Blank,
    /// The document arrived and everything it named arrived with it.
    Ready,
    /// The document arrived; something it named did not. A script that could
    /// not be fetched, a module that would not validate, an empty body.
    Warning,
    /// The document itself did not arrive.
    Error,
}

impl PageOutcome {
    /// The name the window uses. Kept next to the variants so the two cannot
    /// drift, and matched by `LoadStatus` in the frontend's `types`.
    fn name(self) -> &'static str {
        match self {
            Self::Blank => "blank",
            Self::Ready => "ready",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// Where a page's document comes from.
enum PageSource {
    Html {
        html: String,
    },
    /// The bytes a server sent, shown rather than rendered.
    Source {
        text: String,
    },
}

/// How long the window waits for a script the page asked for while running.
///
/// Shorter than the capture's, and the reason is worth stating plainly:
/// `ScriptFetcher::fetch` is synchronous and the page's scripts run on the UI
/// thread, so this blocks the whole window, other tabs included, for as long
/// as it waits. The alternative is what happened before, which was to drop the
/// script and render a page missing whatever it was going to build. A short
/// stall is the better of the two, but only a short one; a page cannot be
/// allowed to freeze the browser because one of its servers went quiet.
///
/// The real answer is an asynchronous script-loading path in the engine, which
/// would not need to choose.
/// How long one `fetch` or `XMLHttpRequest` from the page may take.
///
/// Generous compared to the script deadline, and it can afford to be: this one
/// blocks nothing. The request is asynchronous, the window keeps painting, and
/// the answer arrives on a later poll.
const WINDOW_NETWORK_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

struct BrowserInner {
    state: Mutex<BrowserState>,
    log: Mutex<DebugLog>,
    net: Mutex<Arc<NetProvider>>,
    user_agent_spoofing: Mutex<bool>,
    completed: Mutex<VecDeque<PageBundle>>,
    lifecycle: Mutex<VecDeque<LifecycleMessage>>,
    sleeping_budget: Arc<crate::tab_stash::SleepingBudget>,
    sleep_delay_ns: u64,
    select_address_pending: std::sync::atomic::AtomicBool,
    app: Mutex<Option<ChuzzAppHandle>>,
}

/// Queue embedded-page redraws without blocking network workers on AppKit.
///
/// Runtime module and resource completion can request redraws from workers.
/// A direct macOS redraw from each worker waits for the UI thread, so a page
/// with many resources can occupy the runtime pool with workers waiting for
/// the same thread. Coalescing redraws onto izumo's document-thread queue
/// breaks that cycle.
struct QueuedRedrawShell {
    inner: Arc<dyn ShellProvider>,
    app: ChuzzAppHandle,
    redraw_pending: Arc<AtomicBool>,
    /// The thread that built this shell, which is the document thread.
    document_thread: std::thread::ThreadId,
}

impl QueuedRedrawShell {
    fn new(inner: Arc<dyn ShellProvider>, app: ChuzzAppHandle) -> Self {
        Self {
            inner,
            app,
            redraw_pending: Arc::new(AtomicBool::new(false)),
            document_thread: std::thread::current().id(),
        }
    }
}

impl ShellProvider for QueuedRedrawShell {
    fn request_redraw(&self) {
        // On the document thread there is no worker to unblock, and queueing
        // would hand the script queue a task that counts as runnable work, so
        // an eval in any poll hook would keep a settling document busy forever.
        if std::thread::current().id() == self.document_thread {
            self.inner.request_redraw();
            return;
        }
        if self.redraw_pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let inner = Arc::clone(&self.inner);
        let pending = Arc::clone(&self.redraw_pending);
        if self
            .app
            .run_on_main_thread(move || {
                pending.store(false, Ordering::Release);
                inner.request_redraw();
            })
            .is_err()
        {
            self.redraw_pending.store(false, Ordering::Release);
        }
    }

    fn set_cursor(&self, icon: Option<cursor_icon::CursorIcon>) {
        self.inner.set_cursor(icon);
    }

    fn set_window_title(&self, title: String) {
        self.inner.set_window_title(title);
    }

    fn set_ime_enabled(&self, is_enabled: bool) {
        self.inner.set_ime_enabled(is_enabled);
    }

    fn set_ime_cursor_area(&self, x: f32, y: f32, width: f32, height: f32) {
        self.inner.set_ime_cursor_area(x, y, width, height);
    }

    fn get_clipboard_text(&self) -> Result<String, ClipboardError> {
        self.inner.get_clipboard_text()
    }

    fn set_clipboard_text(&self, text: String) -> Result<(), ClipboardError> {
        self.inner.set_clipboard_text(text)
    }

    fn open_file_dialog(
        &self,
        multiple: bool,
        filter: Option<FileDialogFilter>,
    ) -> Vec<std::path::PathBuf> {
        self.inner.open_file_dialog(multiple, filter)
    }

    fn request_window_close(&self) {
        self.inner.request_window_close();
    }

    fn set_window_minimized(&self, minimized: bool) {
        self.inner.set_window_minimized(minimized);
    }

    fn set_window_maximized(&self, maximized: bool) {
        self.inner.set_window_maximized(maximized);
    }

    fn is_window_maximized(&self) -> bool {
        self.inner.is_window_maximized()
    }

    fn set_window_decorations(&self, decorations: bool) {
        self.inner.set_window_decorations(decorations);
    }

    fn drag_window(&self) {
        self.inner.drag_window();
    }
}

struct BrowserNetWaker(Weak<BrowserInner>);

impl blitz_traits::net::NetWaker for BrowserNetWaker {
    fn wake(&self, _client_id: usize) {
        if let Some(inner) = self.0.upgrade()
            && let Some(app) = inner.app.lock().unwrap().clone()
        {
            app.script_queue().wake();
        }
    }
}

#[derive(Clone)]
pub struct Browser(Arc<BrowserInner>);

impl Browser {
    pub fn new(startup: Option<Url>) -> Self {
        Self::build(startup)
    }

    fn net_waker(&self) -> Arc<dyn blitz_traits::net::NetWaker> {
        Arc::new(BrowserNetWaker(Arc::downgrade(&self.0)))
    }

    fn build(startup: Option<Url>) -> Self {
        let first = startup.unwrap_or_else(|| Url::parse(NEW_TAB_URL).unwrap());
        let user_agent_spoofing = stored_user_agent().spoofing;
        let ua = crate::identity::user_agent_for_spoofing(user_agent_spoofing);
        let inner = Arc::new(BrowserInner {
            state: Mutex::new(BrowserState {
                tabs: vec![TabState {
                    id: 0,
                    engine: PageEngine::Default,
                    script_ms: None,
                    script_error: None,
                    mounted_generation: 0,
                    mounted: None,
                    history: vec![crate::nav::browser_request(first)],
                    pending_navigation: None,
                    current: 0,
                    title: String::new(),
                    loading: false,
                    outcome: PageOutcome::Blank,
                    consecutive_document_failures: 0,
                    generation: 0,
                    life: TabLife::default(),
                    fetch_task: None,
                    stop_pending_scripts: false,
                }],
                records: {
                    let mut records = TabRegistry::default();
                    records.admit(TabId(0)).expect("initial tab admission");
                    records
                },
                active: 0,
                next_tab_id: 1,
                panel: PanelState {
                    collapsed: true,
                    sections: PanelSections {
                        page: true,
                        history: true,
                        network: false,
                        console: false,
                        debugging: true,
                    },
                },
                allow_uncompressed_origins: std::collections::HashSet::new(),
            }),
            log: Mutex::new(DebugLog {
                next_seq: 1,
                entries: VecDeque::new(),
            }),
            net: Mutex::new(Arc::new(NetProvider::with_user_agent(None, &ua))),
            user_agent_spoofing: Mutex::new(user_agent_spoofing),
            completed: Mutex::new(VecDeque::new()),
            lifecycle: Mutex::new(VecDeque::new()),
            sleeping_budget: Arc::new(crate::tab_stash::SleepingBudget::default()),
            sleep_delay_ns: lifecycle::sleep_delay_ns(),
            select_address_pending: std::sync::atomic::AtomicBool::new(false),
            app: Mutex::new(None),
        });
        let browser = Self(inner);
        *browser.0.net.lock().unwrap() =
            Arc::new(NetProvider::with_user_agent(Some(browser.net_waker()), &ua));
        browser
    }

    pub fn attach_app(&self, app: ChuzzAppHandle) {
        *self.0.app.lock().unwrap() = Some(app);
        self.schedule_current(0, false);
    }

    pub fn install_document_lifecycle(&self, document: &mut crate::page_document::PageDocument) {
        self.install_surface_lifecycle();
        #[cfg(unix)]
        {
            let weak = Arc::downgrade(&self.0);
            izumo::set_page_target_provider(move || {
                let Some(inner) = weak.upgrade() else {
                    return Vec::new();
                };
                let state = inner.state.lock().unwrap();
                state
                    .tabs
                    .iter()
                    .map(|tab| {
                        let mounted = tab.mounted.as_ref();
                        let script = mounted.is_some_and(|page| page.script);
                        izumo::PageTarget {
                            owner_document_id: mounted.map(|page| page.owner_document_id),
                            mount_node_id: mounted.map(|page| page.mount_node_id),
                            viewport_node_id: mounted.and_then(|page| page.viewport_node_id),
                            info: blitz_control_protocol::TargetInfo {
                                id: blitz_control_protocol::TargetId::Tab(tab.id),
                                url: tab.request().url.to_string(),
                                title: display_title(&tab.title, &tab.request().url),
                                active: state.active == tab.id,
                                generation: tab.mounted_generation,
                                document_id: mounted.map(|page| page.document_id),
                                capabilities: blitz_control_protocol::TargetCapabilities {
                                    agent: script,
                                    diagnostics: script,
                                    capture: script,
                                    console: script,
                                    runtime_errors: script,
                                    web_gpu: script,
                                },
                            },
                        }
                    })
                    .collect()
            });
            let weak = Arc::downgrade(&self.0);
            izumo::set_page_navigation_handler(move |id, url| {
                let inner = weak.upgrade().ok_or("the browser stopped")?;
                let browser = Browser(inner);
                let destination = {
                    let state = browser.0.state.lock().unwrap();
                    let tab = state
                        .tabs
                        .iter()
                        .find(|tab| tab.id == id)
                        .ok_or("the tab closed")?;
                    tab.request()
                        .url
                        .join(url)
                        .map_err(|error| error.to_string())?
                };
                if browser.navigate_request(id, crate::nav::browser_request(destination)) {
                    Ok(())
                } else {
                    Err("the tab closed".into())
                }
            });
            izumo::set_page_diagnostics_handler(|document, request| {
                use blitz_control_protocol::{DebugResponse, DiagnosticsRequest};
                if let Some(response) = crate::init_scripts::handle(&request) {
                    return response;
                }
                if let DiagnosticsRequest::Evaluate { script } = request {
                    let result = if let Some(page) = (document as &mut dyn std::any::Any)
                        .downcast_mut::<crate::page_document::PageDocument>(
                    ) {
                        page.eval_json(&script)
                    } else {
                        #[cfg(feature = "ekojit")]
                        let downcast = (document as &mut dyn std::any::Any)
                            .downcast_mut::<crate::page_native_driver::PageNativeDriver>(
                        );
                        #[cfg(not(feature = "ekojit"))]
                        let downcast = (document as &mut dyn std::any::Any)
                            .downcast_mut::<crate::page_public_driver::PagePublicDriver>(
                        );
                        if let Some(page) = downcast {
                            crate::page_document::PageRuntimeDriver::eval_json(page, &script)
                        } else {
                            Err("document is not owned by the page runtime".to_string())
                        }
                    };
                    return match result {
                        Ok(value) => DebugResponse::Evaluated(value),
                        Err(message) => DebugResponse::Error(
                            blitz_control_protocol::target::error("scriptError", &message),
                        ),
                    };
                }
                match request {
                    DiagnosticsRequest::WebGpuInspect
                    | DiagnosticsRequest::WebGpuCapture { .. }
                    | DiagnosticsRequest::WebGpuBuffer { .. } => {
                        DebugResponse::Error(blitz_control_protocol::target::error(
                            "unsupportedRequest",
                            "GPU diagnostics require an engine DocumentHost adapter",
                        ))
                    }
                    _ => DebugResponse::Error(blitz_control_protocol::target::error(
                        "unsupportedRequest",
                        "unsupported page diagnostic",
                    )),
                }
            });
        }
        let browser = self.clone();
        let mut pending = VecDeque::new();
        let host = document.application_host();
        host.add_poll_hook(
            document,
            Box::new(move |document, _| browser.poll_document(document, &mut pending)),
        );
    }

    pub(crate) fn net(&self) -> Arc<NetProvider> {
        Arc::clone(&self.0.net.lock().unwrap())
    }

    /// Open the profile jar and optional cache before the first tab is scheduled.
    pub async fn open_cookie_profile(
        &self,
        directory: impl AsRef<std::path::Path>,
    ) -> Result<(), crate::cookie_store::CookieStoreError> {
        let directory = directory.as_ref().to_owned();
        let cookies = Arc::new(crate::cookie_store::BrowserCookieStore::open(&directory).await?);
        let cache_cipher: Arc<dyn blitz_net::CacheCipher> = Arc::new(cookies.cipher());
        let cache = match nagoya::spawn(async move {
            blitz_net::PrivateCache::open_with_cipher(directory, Some(cache_cipher)).await
        })
        .await
        {
            Some(Ok(cache)) => Some(cache),
            Some(Err(error)) => {
                eprintln!("chuzz: could not open HTTP cache: {error}");
                None
            }
            None => {
                eprintln!("chuzz: HTTP cache opener was cancelled");
                None
            }
        };
        let user_agent_spoofing = *self.0.user_agent_spoofing.lock().unwrap();
        *self.0.net.lock().unwrap() = Arc::new(NetProvider::with_user_agent_cookies_and_cache(
            Some(self.net_waker()),
            &crate::identity::user_agent_for_spoofing(user_agent_spoofing),
            cookies,
            cache,
        ));
        Ok(())
    }

    /// Drain profile writes during orderly application shutdown.
    pub async fn flush_cookie_store(&self) -> Result<(), crate::cookie_store::CookieStoreError> {
        let net = self.net();
        let cookies = net.cookie_store().flush().await;
        if let Some(cache) = net.http_cache() {
            match nagoya::spawn(async move { cache.flush().await }).await {
                Some(Ok(())) => {}
                Some(Err(error)) => eprintln!("chuzz: could not flush HTTP cache: {error}"),
                None => eprintln!("chuzz: HTTP cache flush was cancelled"),
            }
        }
        cookies
    }

    fn app(&self) -> Option<ChuzzAppHandle> {
        self.0.app.lock().unwrap().clone()
    }

    fn snapshots(&self) -> (Vec<FrontendTab>, u64, PanelState, StatusReadout) {
        let state = self.0.state.lock().unwrap();
        let tabs: Vec<_> = state.tabs.iter().map(TabState::snapshot).collect();
        let active = state.active;
        let active_tab = state.tabs.iter().find(|tab| tab.id == active).unwrap();
        let (memory_data_bytes, memory_exec_bytes, memory_pres_bytes) =
            page_memory_breakdown_bytes();
        let status = StatusReadout {
            // The same vocabulary the tab dot uses. Two names for the same
            // state is how a strip and a dot end up disagreeing about the tab
            // they are both describing.
            status: active_tab.snapshot().status,
            url: active_tab.request().url.to_string(),
            tab_count: tabs.len(),
            node_count: 0,
            transferred: "0 B",
            sleeping_bytes: self.0.sleeping_budget.used(),
            sleeping_warning: self.0.sleeping_budget.warning(),
            live_page_count: state
                .tabs
                .iter()
                .filter(|tab| {
                    tab.mounted.is_some()
                        || tab
                            .life
                            .release
                            .as_ref()
                            .is_some_and(|receipt| !receipt.complete())
                })
                .count(),
            memory_data_bytes,
            memory_exec_bytes,
            memory_pres_bytes,
        };
        (tabs, active, state.panel.clone(), status)
    }

    /// Record something the browser did, for the debugging panel.
    fn note(&self, level: &'static str, source: &'static str, message: impl Into<String>) {
        let message = message.into();
        if std::env::var_os("CHUZZ_STDERR_LOGS").is_some() {
            eprintln!("chuzz: {source}: {message}");
        }
        let entry = self.0.log.lock().unwrap().push(level, source, message);
        if let Some(app) = self.app() {
            let _ = app.emit("debug-entry", entry);
        }
    }

    fn emit_state(&self) {
        let Some(app) = self.app() else { return };
        let (tabs, active, panel, status) = self.snapshots();
        let _ = app.emit("tabs-changed", tabs);
        let _ = app.emit("active-tab-changed", active);
        let _ = app.emit("panel-changed", panel);
        let _ = app.emit("status-changed", status);
    }

    /// Run the document's poll hooks soon. `poll_document` drains what was
    /// pushed and reports whether the browser UI changed; the wake itself is
    /// not a change, or every surface paint event would schedule another paint.
    fn wake_document(&self) {
        if let Some(app) = self.app() {
            app.script_queue().wake();
        }
    }

    fn schedule_current(&self, tab_id: u64, revalidate: bool) {
        let net = self.net();
        let (request, generation) = {
            let mut state = self.0.state.lock().unwrap();
            let Some(tab) = state.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                return;
            };
            tab.script_ms = None;
            tab.script_error = None;
            tab.generation = tab
                .generation
                .checked_add(1)
                .expect("document generation exhausted");
            let generation = tab.generation;
            if tab.life.phase == TabPhase::Discarding {
                tab.life.wake_requested = true;
                return;
            }
            if tab.life.phase == TabPhase::Freezing {
                tab.loading = true;
                return;
            }
            if tab.life.discarded
                && tab.mounted.is_none()
                && !matches!(tab.request().method.as_str(), "GET" | "HEAD")
            {
                tab.life.phase = TabPhase::RestoreFailed;
                tab.life.reason = "reload-requires-resubmission";
                tab.loading = false;
                tab.outcome = PageOutcome::Error;
                drop(state);
                self.emit_state();
                return;
            }
            tab.life.cancel_deadline();
            tab.life.cancel_restore();
            tab.stop_pending_scripts = false;
            if let Some(task) = tab.fetch_task.take() {
                task.cancel();
            }
            if let Some(signal) = tab.life.load_signal.take() {
                blitz_traits::net::AbortController { signal }.abort();
            }

            let replay = tab.pending_navigation.is_none();
            let mut request = tab.request().clone();
            if replay {
                let non_browser_resubmission =
                    !matches!(&request.initiator, blitz_traits::net::Initiator::Browser(_))
                        && (!matches!(request.method.as_str(), "GET" | "HEAD")
                            || !matches!(request.body, blitz_traits::net::Body::Empty));
                let missing_document_source = matches!(
                    &request.initiator,
                    blitz_traits::net::Initiator::Document(_)
                ) && request.initiator.document_url().is_none();
                if non_browser_resubmission || missing_document_source {
                    tab.life.phase = TabPhase::RestoreFailed;
                    tab.life.reason = "reload-requires-resubmission";
                    tab.loading = false;
                    tab.outcome = PageOutcome::Error;
                    drop(state);
                    self.emit_state();
                    return;
                }
                match &request.initiator {
                    blitz_traits::net::Initiator::Browser(_) => {
                        request.initiator = net.browser_initiator(request.url.clone());
                    }
                    blitz_traits::net::Initiator::Document(_) => {
                        if let Some(source) = request.initiator.document_url().cloned() {
                            request.initiator = request.initiator.child(source);
                        }
                    }
                    blitz_traits::net::Initiator::Unknown => {}
                }
            }

            if tab.life.discarded && tab.mounted.is_none() {
                tab.life.phase = TabPhase::Waking;
            } else if tab.mounted.is_some() {
                tab.life.phase = TabPhase::Live;
            }
            tab.life.await_preview = false;
            tab.loading = true;
            let signal = blitz_traits::net::AbortSignal::default();
            tab.life.load_signal = Some(signal.clone());
            request.signal = Some(signal);
            (request, generation)
        };
        self.0
            .state
            .lock()
            .unwrap()
            .records
            .loading(TabId(tab_id), DocumentGeneration(generation));
        self.arm_restore(tab_id, generation);
        self.attached_lifecycle(tab_id);
        self.emit_state();

        // Legacy guest URLs receive the same refusal as the retired entry points.
        if request.url.path().ends_with(".wasm") {
            self.0.completed.lock().unwrap().push_back(PageBundle {
                net: self.net(),
                tab_id,
                generation,
                resolved_url: request.url.to_string(),
                source: PageSource::Html {
                    html: error_html(&crate::wasm_retired::WasmUnsupported.to_string()),
                },
                outcome: PageOutcome::Error,
                navigation_loaded: false,
            });
            self.wake_document();
            return;
        }

        let browser = self.clone();
        let task = nagoya::spawn(async move {
            let bundle = fetch_page(&browser, tab_id, generation, request, revalidate).await;
            browser.0.completed.lock().unwrap().push_back(bundle);
            browser.wake_document();
        });
        if let Some(tab) = self
            .0
            .state
            .lock()
            .unwrap()
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id && tab.generation == generation)
        {
            tab.fetch_task = Some(task);
        }
    }

    fn navigate_request(&self, tab_id: u64, request: Request) -> bool {
        if request.url.scheme() == "chuzz-uncompressed-allow" {
            if let Some(origin) = request.url.as_str().strip_prefix("chuzz-uncompressed-allow:")
                && !origin.is_empty()
            {
                self.0
                    .state
                    .lock()
                    .unwrap()
                    .allow_uncompressed_origins
                    .insert(origin.to_owned());
            }
            self.schedule_current(tab_id, true);
            return true;
        }
        {
            let mut state = self.0.state.lock().unwrap();
            let Some(tab) = state.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                return false;
            };
            tab.life.navigate();
            tab.pending_navigation = Some(request);
            tab.title.clear();
        }
        self.schedule_current(tab_id, false);
        true
    }

    fn record_document_result(&self, tab_id: u64, generation: u64, successful: bool) {
        let newly_degraded = {
            let mut state = self.0.state.lock().unwrap();
            let Some(tab) = state
                .tabs
                .iter_mut()
                .find(|tab| tab.id == tab_id && tab.generation == generation)
            else {
                return;
            };
            tab.record_document_result(successful)
        };
        if newly_degraded {
            self.note(
                "error",
                "document-recovery-degraded",
                format!(
                    "document-recovery-degraded: tab {tab_id}, generation {generation}, \
                     {DOCUMENT_RECOVERY_FAILURE_LIMIT} consecutive load/attach failures; \
                     page-origin navigation is disabled; use reload or the address bar to recover"
                ),
            );
        }
    }

    fn document_attach_failed(&self, tab_id: u64, generation: u64) -> bool {
        {
            let mut state = self.0.state.lock().unwrap();
            let Some(tab) = state
                .tabs
                .iter_mut()
                .find(|tab| tab.id == tab_id && tab.generation == generation)
            else {
                return false;
            };
            tab.loading = false;
            tab.outcome = PageOutcome::Error;
            tab.pending_navigation = None;
            tab.life.cancel_restore();
            if let Some(signal) = tab.life.load_signal.take() {
                blitz_traits::net::AbortController { signal }.abort();
            }
            if tab.life.phase == TabPhase::Waking {
                tab.life.phase = TabPhase::RestoreFailed;
                tab.life.reason = "document-attach-failed";
                tab.life.preview_surface.take();
            }
        }
        self.record_document_result(tab_id, generation, false);
        self.note(
            "error",
            "page",
            format!(
                "document-attach-failed: tab {tab_id}, generation {generation}; \
                 no automatic retry"
            ),
        );
        true
    }

    fn poll_document(
        &self,
        ui: &mut dyn blitz_dom::Document,
        pending: &mut VecDeque<PageBundle>,
    ) -> bool {
        if self
            .0
            .select_address_pending
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            ui.inner_mut().select_all_focused_text_input();
        }
        let stopped_mounts: Vec<u64> = {
            let mut state = self.0.state.lock().unwrap();
            state
                .tabs
                .iter_mut()
                .filter_map(|tab| {
                    if std::mem::take(&mut tab.stop_pending_scripts) {
                        tab.mounted.as_ref().map(|m| m.mount_node_id)
                    } else {
                        None
                    }
                })
                .collect()
        };
        for mount in stopped_mounts {
            let mut owner = ui.inner_mut();
            if let Some(page) = owner
                .subdoc_mut(NodeId::from_u64(mount))
                .and_then(|page| {
                    (page as &mut dyn std::any::Any)
                        .downcast_mut::<crate::page_document::PageDocument>()
                })
            {
                page.cancel_pending_scripts();
            }
        }
        pending.extend(self.0.completed.lock().unwrap().drain(..));
        // Prioritize the active tab so background tab loads never delay it.
        let active_id = self.0.state.lock().unwrap().active;
        if let Some(pos) = pending.iter().position(|b| b.tab_id == active_id)
            && pos > 0
            && let Some(active_bundle) = pending.remove(pos)
        {
            pending.push_front(active_bundle);
        }
        let mut retained = VecDeque::new();
        let mut changed = self.poll_lifecycle(ui);
        // Sync SPA history.pushState / replaceState URL updates from the active
        // mounted subdocument into the tab's address bar state.
        let active_mount = {
            let state = self.0.state.lock().unwrap();
            state
                .tabs
                .iter()
                .find(|tab| tab.id == active_id)
                .and_then(|tab| tab.mounted.as_ref().map(|m| m.mount_node_id))
        };
        if let Some(mount) = active_mount {
            let live_url = {
                let owner = ui.inner();
                owner
                    .subdoc(NodeId::from_u64(mount))
                    .map(|page| page.inner().url().clone())
            };
            if let Some(live_url) = live_url {
                let mut state = self.0.state.lock().unwrap();
                if let Some(tab) = state.tabs.iter_mut().find(|tab| tab.id == active_id)
                    && !tab.loading
                    && tab.history[tab.current].url != live_url
                {
                    tab.history[tab.current].url = live_url;
                    changed = true;
                }
            }
        }
        let mut attached_this_tick = false;

        while let Some(bundle) = pending.pop_front() {
            if attached_this_tick {
                retained.push_back(bundle);
                continue;
            }
            let engine = {
                let state = self.0.state.lock().unwrap();
                state
                    .tabs
                    .iter()
                    .find(|tab| tab.id == bundle.tab_id)
                    .filter(|tab| tab.generation == bundle.generation)
                    .map(|tab| tab.engine)
            };
            let Some(engine) = engine else {
                continue;
            };

            let Some(target) = page_node(&ui.inner(), bundle.tab_id) else {
                retained.push_back(bundle);
                continue;
            };

            // Capture the departing realm before replacing its mount. Session
            // buckets belong to the tab and origin, and survive ordinary links
            // as well as the separate sleep/restore stash.
            let old_mount = self
                .0
                .state
                .lock()
                .unwrap()
                .tabs
                .iter()
                .find(|tab| tab.id == bundle.tab_id)
                .and_then(|tab| tab.mounted.as_ref().map(|mount| mount.mount_node_id));
            if let Some(mount) = old_mount {
                let previous = {
                    let mut owner = ui.inner_mut();
                    owner
                        .subdoc_mut(NodeId::from_u64(mount))
                        .and_then(|page| {
                            (page as &mut dyn std::any::Any)
                                .downcast_mut::<crate::page_document::PageDocument>()
                        })
                        .and_then(|page| {
                            let origin = page.inner().url().origin();
                            if !matches!(origin, url::Origin::Tuple(..)) {
                                return None;
                            }
                            match page.capture_session(&self.0.sleeping_budget) {
                                Ok(bucket) => Some((origin.ascii_serialization(), bucket)),
                                Err(error) => {
                                    self.note("warn", "session", error.to_string());
                                    None
                                }
                            }
                        })
                };
                if let Some((origin, bucket)) = previous
                    && let Some(tab) =
                        self.0.state.lock().unwrap().tabs.iter_mut().find(|tab| {
                            tab.id == bundle.tab_id && tab.generation == bundle.generation
                        })
                {
                    match bucket {
                        Some(bucket) => {
                            tab.life.sessions.insert(origin, bucket);
                        }
                        None => {
                            tab.life.sessions.remove(&origin);
                        }
                    }
                }
            }

            let direct_shell = ui.inner().shell_provider.clone();
            let shell_provider: Arc<dyn ShellProvider> = match self.app() {
                Some(app) => Arc::new(QueuedRedrawShell::new(direct_shell, app)),
                None => direct_shell,
            };

            let net = Arc::clone(&bundle.net);
            let lifetime = blitz_dom::release::Teardown::new();
            let page_signal = blitz_traits::net::AbortSignal::default();
            let page_net = Arc::new(crate::tab_resources::PageNet {
                net: Arc::clone(&net),
                lifetime: Arc::clone(&lifetime),
            });
            let make_config = || DocumentConfig {
                base_url: Some(bundle.resolved_url.clone()),
                net_provider: Some(Arc::clone(&page_net) as _),
                teardown: Some(Arc::clone(&lifetime)),
                abort_signal: Some(page_signal.clone()),
                navigation_provider: Some(Arc::new(PageNavigation {
                    browser: Arc::downgrade(&self.0),
                    tab_id: bundle.tab_id,
                    initiator: net.initiator(),
                })),
                shell_provider: Some(shell_provider.clone()),
                html_parser_provider: Some(Arc::new(HtmlProvider)),
                defer_system_fonts: true,
                ..Default::default()
            };
            // Preserve the outcome established during loading.
            let outcome = bundle.outcome;
            let script_document = matches!(&bundle.source, PageSource::Html { .. });
            let prepared = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (|| -> Result<(Box<dyn blitz_dom::Document>, String), String> {
                    let (page, title): (Box<dyn blitz_dom::Document>, String) = match bundle.source
                    {
                        PageSource::Html { html } => {
                            let base = Url::parse(&bundle.resolved_url).ok();
                            let host_config = crate::script_host::HostInstallContext {
                                net: Arc::clone(&net),
                                base: base.clone(),
                                deadline: WINDOW_NETWORK_DEADLINE,
                                // Host timers and asynchronous bridge work
                                // must wake a sleeping window even when the
                                // document runtime has no task waker bound.
                                wake: crate::net_bridge::PageWake::new(shell_provider.clone()),
                                lifetime: Arc::clone(&lifetime),
                                signal: page_signal.clone(),
                                frame: None,
                                session_backing: base.as_ref().and_then(|base| {
                                    self.0
                                        .state
                                        .lock()
                                        .unwrap()
                                        .tabs
                                        .iter()
                                        .find(|tab| {
                                            tab.id == bundle.tab_id
                                                && tab.generation == bundle.generation
                                        })
                                        .and_then(|tab| {
                                            tab.life
                                                .sessions
                                                .get(&base.origin().ascii_serialization())
                                                .cloned()
                                        })
                                }),
                            };
                            let mut page =
                                crate::page_document::PageDocument::from_html_for_engine(
                                    Arc::<str>::from(html),
                                    make_config(),
                                    host_config,
                                    engine,
                                )?;
                            self.prepare_tab_page(
                                &mut page,
                                bundle.tab_id,
                                bundle.generation,
                                &bundle.resolved_url,
                            )?;
                            // PageDocument construction binds the native host
                            // to this runtime; seed restore state before the
                            // guest's first script runs in that same realm.
                            // Defer initial script execution until after the
                            // document is mounted so HTML paints immediately
                            // and scrolling/tab switching are not blocked by
                            // external script fetches or compilation.
                            page.defer_execute_scripts();
                            let title = page
                                .inner()
                                .find_title_node()
                                .map(|node| node.text_content())
                                .unwrap_or_default();
                            (Box::new(page), title)
                        }
                        PageSource::Source { text } => {
                            let page = blitz_html::HtmlDocument::from_html(
                                &source_html(&text),
                                make_config(),
                            )
                            .into_inner();
                            (Box::new(page), format!("source of {}", bundle.resolved_url))
                        }
                    };
                    Ok((page, title))
                })()
            }));
            let (page, title) = match prepared {
                Ok(Ok(prepared)) => prepared,
                Ok(Err(_)) => {
                    changed |= self.document_attach_failed(bundle.tab_id, bundle.generation);
                    continue;
                }
                Err(_) => {
                    changed |= self.document_attach_failed(bundle.tab_id, bundle.generation);
                    continue;
                }
            };
            self.note(
                "info",
                "page",
                format!(
                    "attached {} to tab {} as {}",
                    bundle.resolved_url,
                    bundle.tab_id,
                    outcome.name()
                ),
            );
            let failed_wake = outcome == PageOutcome::Error
                && self
                    .0
                    .state
                    .lock()
                    .unwrap()
                    .tabs
                    .iter()
                    .any(|tab| tab.id == bundle.tab_id && tab.life.phase == TabPhase::Waking);
            if failed_wake {
                self.record_document_result(bundle.tab_id, bundle.generation, false);
                let receipt = page.dispose();
                let mut state = self.0.state.lock().unwrap();
                if let Some(tab) = state
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.id == bundle.tab_id && tab.generation == bundle.generation)
                {
                    tab.loading = false;
                    tab.life.phase = TabPhase::RestoreFailed;
                    tab.life.cancel_restore();
                    tab.life.reason = "reload-failed";
                    tab.life.preview_surface.take();
                    tab.outcome = outcome;
                }
                drop(state);
                if !receipt.complete() {
                    self.track_release(bundle.tab_id, receipt);
                }
                changed = true;
                continue;
            }
            let mounted = MountedPage {
                owner_document_id: ui.inner().id() as u64,
                mount_node_id: target.as_u64(),
                viewport_node_id: ui
                    .inner()
                    .query_selector(".page-stack")
                    .ok()
                    .flatten()
                    .map(NodeId::as_u64),
                document_id: page.id() as u64,
                script: script_document,
                page_signal: page_signal.clone(),
            };
            let still_current = {
                let state = self.0.state.lock().unwrap();
                state
                    .tabs
                    .iter()
                    .any(|tab| tab.id == bundle.tab_id && tab.generation == bundle.generation)
            };
            if !still_current {
                continue;
            }
            // Keep the browser state mutex outside the engine unwind boundary.
            let attached = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ui.inner_mut().set_sub_document(target, page);
            }));
            if attached.is_err() {
                changed |= self.document_attach_failed(bundle.tab_id, bundle.generation);
                continue;
            }
            {
                let mut state = self.0.state.lock().unwrap();
                let Some(tab) = state
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.id == bundle.tab_id && tab.generation == bundle.generation)
                else {
                    continue;
                };
                let resolved_url = Url::parse(&bundle.resolved_url).ok();
                tab.mounted_generation += 1;
                tab.mounted = Some(mounted);
                if bundle.navigation_loaded {
                    if let Some(url) = resolved_url {
                        if let Some(mut request) = tab.pending_navigation.take() {
                            if request.url != url
                                && !matches!(request.method.as_str(), "GET" | "HEAD")
                            {
                                request.method = blitz_traits::net::Method::GET;
                                request.body = blitz_traits::net::Body::Empty;
                            }
                            request.url = url;
                            tab.history.truncate(tab.current + 1);
                            tab.history.push(request);
                            tab.current += 1;
                            if tab.history.len() > 128 {
                                tab.history.remove(0);
                                tab.current -= 1;
                            }
                        } else {
                            if tab.history[tab.current].url != url
                                && !matches!(tab.history[tab.current].method.as_str(), "GET" | "HEAD")
                            {
                                tab.history[tab.current].method = blitz_traits::net::Method::GET;
                                tab.history[tab.current].body = blitz_traits::net::Body::Empty;
                            }
                            tab.history[tab.current].url = url;
                        }
                    } else {
                        tab.pending_navigation = None;
                    }
                } else {
                    tab.pending_navigation = None;
                }
                tab.title = title;
                tab.loading = false;
                tab.life.visible = false;
                if !tab.life.ever_live {
                    tab.life.hidden_at = nagoya::now_ns();
                    tab.life.ever_live = true;
                }
                tab.life.preview_surface.take();
                if tab.life.phase != TabPhase::Waking {
                    tab.life.phase = TabPhase::Live;
                }
                tab.outcome = outcome;
                state
                    .records
                    .attached(TabId(bundle.tab_id), DocumentGeneration(bundle.generation));
            }
            self.record_document_result(
                bundle.tab_id,
                bundle.generation,
                bundle.navigation_loaded && outcome != PageOutcome::Error,
            );
            self.attached_lifecycle(bundle.tab_id);
            self.wake_document();
            changed = true;
            attached_this_tick = true;
        }

        let has_more = !retained.is_empty();
        *pending = retained;
        if has_more {
            self.wake_document();
        }
        if changed {
            self.emit_state();
        }
        changed
    }
}

struct PageNavigation {
    browser: Weak<BrowserInner>,
    tab_id: u64,
    initiator: blitz_traits::net::Initiator,
}

impl NavigationProvider for PageNavigation {
    fn navigate_to(&self, options: NavigationOptions) {
        if let Some(inner) = self.browser.upgrade() {
            let browser = Browser(inner);
            {
                let state = browser.0.state.lock().unwrap();
                if state
                    .tabs
                    .iter()
                    .find(|tab| tab.id == self.tab_id)
                    .is_none_or(TabState::recovery_degraded)
                {
                    return;
                }
            }
            browser.navigate_request(
                self.tab_id,
                options.into_request().initiator(self.initiator.clone()),
            );
        }
    }
}

pub(crate) fn page_node(document: &blitz_dom::BaseDocument, tab_id: u64) -> Option<NodeId> {
    if let Some(node) = document.get_element_by_id(&format!("chuzz-page-{tab_id}")) {
        return Some(node);
    }
    let tab_id = tab_id.to_string();
    document
        .query_selector_all("web-view")
        .ok()?
        .into_iter()
        .find(|node_id| {
            document
                .get_node(*node_id)
                .and_then(|node| node.element_data())
                .is_some_and(|element| {
                    element.attrs.iter().any(|attr| {
                        attr.name.local.as_ref() == "data-tab-id" && attr.value == tab_id
                    })
                })
        })
}

fn revalidate(request: &mut Request) {
    request.headers.insert(
        blitz_traits::net::http::header::CACHE_CONTROL,
        blitz_traits::net::http::HeaderValue::from_static("no-cache"),
    );
}

async fn fetch_page(
    browser: &Browser,
    tab_id: u64,
    generation: u64,
    mut request: Request,
    force_revalidate: bool,
) -> PageBundle {
    let mut net = browser.net();
    if matches!(request.initiator, blitz_traits::net::Initiator::Browser(_)) {
        request.initiator = net.browser_initiator(request.url.clone());
    }
    let navigation = request.initiator.clone();
    browser.note("info", "nav", format!("navigating to {}", request.url));
    if let Some(html) = crate::internal_pages::html_for(&request.url) {
        return PageBundle {
            net: Arc::clone(&net),
            tab_id,
            generation,
            resolved_url: request.url.to_string(),
            source: PageSource::Html { html },
            outcome: PageOutcome::Ready,
            navigation_loaded: true,
        };
    }
    if request.url.scheme() == "about" {
        return PageBundle {
            net: Arc::clone(&net),
            tab_id,
            generation,
            resolved_url: request.url.to_string(),
            source: PageSource::Html {
                html: BLANK_HTML.to_owned(),
            },
            outcome: PageOutcome::Blank,
            navigation_loaded: true,
        };
    }
    // `view-source:` is answered by fetching what it names and showing the
    // bytes instead of rendering them. The prefix stays on the tab's URL, so
    // history and the address bar hold it like any other address.
    if request.url.scheme() == "view-source" {
        let inner = request.url.path().to_owned();
        // The outcome tracks whether the *bytes arrived*, not whether the
        // source document rendered. A view-source tab that shows a fetch
        // failure is a red tab showing what went wrong, which is the same
        // reading as an ordinary failed page.
        let (source, outcome) = match Url::parse(&inner) {
            Ok(url) => match net
                .fetch_async(Request::get(url.clone()).initiator(
                    if matches!(navigation, blitz_traits::net::Initiator::Browser(_)) {
                        net.browser_initiator(url.clone())
                    } else {
                        navigation.clone()
                    },
                ))
                .await
            {
                Ok((_, bytes)) => {
                    browser.note(
                        "info",
                        "net",
                        format!("fetched {inner} for view-source, {} bytes", bytes.len()),
                    );
                    (decode_body(&bytes), PageOutcome::Ready)
                }
                Err(error) => {
                    browser.note(
                        "error",
                        "net",
                        format!("could not fetch {inner}: {error:?}"),
                    );
                    if let blitz_net::ProviderError::TlsPolicy(reason) = &error {
                        return PageBundle {
                            net: Arc::clone(&net),
                            tab_id,
                            generation,
                            resolved_url: request.url.to_string(),
                            source: PageSource::Html {
                                html: crate::internal_pages::tls_refused_html(&url, *reason),
                            },
                            outcome: PageOutcome::Error,
                            navigation_loaded: false,
                        };
                    }
                    (
                        format!("could not fetch {inner}: {error:?}"),
                        PageOutcome::Error,
                    )
                }
            },
            Err(error) => (format!("{inner} is not a URL: {error}"), PageOutcome::Error),
        };
        return PageBundle {
            net: Arc::clone(&net),
            tab_id,
            generation,
            resolved_url: request.url.to_string(),
            source: PageSource::Source { text: source },
            outcome,
            navigation_loaded: outcome != PageOutcome::Error,
        };
    }
    if force_revalidate {
        revalidate(&mut request);
    }
    let requested_url = request.url.to_string();

    let (resolved_url, bytes, wire_encoding) =
        match net.fetch_document_with_encoding_async(request).await {
            Ok(response) => response,
            Err(error) => {
            browser.note(
                "error",
                "net",
                format!("{requested_url} did not load: {error:?}"),
            );
            return PageBundle {
                net: Arc::clone(&net),
                tab_id,
                generation,
                resolved_url: requested_url.clone(),
                source: PageSource::Html {
                    html: match &error {
                        blitz_traits::platform::FetchError::TlsPolicy(reason) => {
                            let url = Url::parse(&requested_url).expect("request URL is valid");
                            crate::internal_pages::tls_refused_html(&url, *reason)
                        }
                        _ => error_html(&format!("{error:?}")),
                    },
                },
                outcome: PageOutcome::Error,
                navigation_loaded: false,
            };
        }
    };
    let resolved = Url::parse(&resolved_url).expect("provider returned a URL");
    if wire_encoding.as_deref() == Some("identity") {
        let is_local = matches!(
            resolved.host_str(),
            Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
        );
        let origin = resolved.origin().ascii_serialization();
        let allowed = is_local
            || browser
                .0
                .state
                .lock()
                .unwrap()
                .allow_uncompressed_origins
                .contains(&origin);
        if !allowed {
            browser.note(
                "warn",
                "net",
                format!(
                    "uncompressed document rejected for {resolved_url} ({} bytes)",
                    bytes.len()
                ),
            );
            return PageBundle {
                net: Arc::clone(&net),
                tab_id,
                generation,
                resolved_url,
                source: PageSource::Html {
                    html: crate::internal_pages::uncompressed_rejected_html(&resolved, bytes.len()),
                },
                outcome: PageOutcome::Error,
                navigation_loaded: false,
            };
        }
    }
    // Worst-wins from here: the document arrived, so the floor is Ready, and
    // each thing the page named that did not arrive can only raise it.
    net = Arc::new(net.for_document(resolved, &navigation));
    let mut outcome = PageOutcome::Ready;
    browser.note(
        "info",
        "net",
        format!("loaded {resolved_url}, {} bytes", bytes.len()),
    );
    if let Some(enc) = wire_encoding
        .as_deref()
        .filter(|e| matches!(*e, "gzip" | "deflate"))
    {
        browser.note(
            "warn",
            "net",
            format!("compression fallback ({enc}) for {resolved_url}"),
        );
    }
    let html = if bytes.is_empty() {
        // A 200 with nothing in it is not a failed load and not a good one.
        // The reader gets a page explaining that, and a tab that says so.
        outcome = outcome.max(PageOutcome::Warning);
        browser.note("warn", "net", "the server returned an empty body");
        EMPTY_HTML.to_owned()
    } else {
        decode_owned_body(bytes)
    };
    // The bound page runtime admits external sources through this navigation
    // provider when it encounters each script in document order.
    PageBundle {
        net: Arc::clone(&net),
        tab_id,
        generation,
        resolved_url,
        source: PageSource::Html { html },
        outcome,
        navigation_loaded: true,
    }
}

#[derive(Deserialize)]
struct NoArgs {}

#[derive(Deserialize)]
struct TabArgs {
    id: u64,
}

#[derive(Deserialize)]
struct OpenTabArgs {
    engine: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
struct NavigateArgs {
    id: u64,
    input: String,
}

#[derive(Deserialize)]
struct PanelCollapsedArgs {
    collapsed: bool,
}

#[derive(Deserialize)]
struct SectionArgs {
    section: String,
}

#[derive(Deserialize)]
struct DebugLogArgs {
    since: Option<u64>,
}

#[derive(Deserialize)]
struct UserAgentSpoofingArgs {
    spoofing: bool,
}

#[derive(Deserialize)]
struct PruneCookieDomainArgs {
    domain: String,
}

#[derive(Deserialize)]
struct DiagnosticsArgs {
    inspection: bool,
    profiling: bool,
}

fn command_handler<A, R>(
    browser: &Arc<Browser>,
    handler: impl Fn(Arc<Browser>, A) -> Result<R, String> + Send + Sync + 'static,
) -> izumo::CommandHandler
where
    A: DeserializeOwned,
    R: Serialize,
{
    let browser = Arc::clone(browser);
    Arc::new(move |args| {
        let args = serde_json::from_value(args)
            .map_err(|error| format!("invalid command arguments: {error}"))?;
        let reply = handler(Arc::clone(&browser), args)?;
        serde_json::to_value(reply)
            .map_err(|error| format!("could not serialize command reply: {error}"))
    })
}

/// JSON handlers for the chrome's existing command names.
///
/// Register these on the izumo builder using the same Arc passed to manage.
pub fn commands(browser: Arc<Browser>) -> [(&'static str, izumo::CommandHandler); 25] {
    [
        (
            "list_tabs",
            command_handler(&browser, |browser, _: NoArgs| Ok(list_tabs(browser))),
        ),
        (
            "active_tab_id",
            command_handler(&browser, |browser, _: NoArgs| Ok(active_tab_id(browser))),
        ),
        (
            "select_tab",
            command_handler(&browser, |browser, args: TabArgs| {
                select_tab(browser, args.id)
            }),
        ),
        (
            "open_tab",
            command_handler(&browser, |browser, args: OpenTabArgs| {
                match args.engine.as_deref() {
                    None | Some("default") => open_tab(browser, args.url),
                    #[cfg(feature = "v8")]
                    Some("v8") => open_tab_record(browser, args.url, true, PageEngine::V8),
                    Some(_) => Err("Requested page engine is unavailable".into()),
                }
            }),
        ),
        (
            "open_dormant_tab",
            command_handler(&browser, |browser, args: OpenTabArgs| {
                open_dormant_tab(browser, args.url)
            }),
        ),
        (
            "close_tab",
            command_handler(&browser, |browser, args: TabArgs| {
                close_tab(browser, args.id);
                Ok(())
            }),
        ),
        (
            "navigate",
            command_handler(&browser, |browser, args: NavigateArgs| {
                Ok(navigate(browser, args.id, args.input))
            }),
        ),
        (
            "go_back",
            command_handler(&browser, |browser, args: TabArgs| {
                go_back(browser, args.id);
                Ok(())
            }),
        ),
        (
            "go_forward",
            command_handler(&browser, |browser, args: TabArgs| {
                go_forward(browser, args.id);
                Ok(())
            }),
        ),
        (
            "sleep_tab",
            command_handler(&browser, |browser, args: TabArgs| {
                sleep_tab(browser, args.id)
            }),
        ),
        (
            "wake_tab",
            command_handler(&browser, |browser, args: TabArgs| {
                wake_tab(browser, args.id)
            }),
        ),
        (
            "reload",
            command_handler(&browser, |browser, args: TabArgs| {
                reload(browser, args.id);
                Ok(())
            }),
        ),
        (
            "stop",
            command_handler(&browser, |browser, args: TabArgs| {
                stop(browser, args.id);
                Ok(())
            }),
        ),
        (
            "select_address_all",
            command_handler(&browser, |browser, _: NoArgs| {
                browser
                    .0
                    .select_address_pending
                    .store(true, std::sync::atomic::Ordering::Release);
                browser.wake_document();
                Ok(())
            }),
        ),
        (
            "panel_state",
            command_handler(&browser, |browser, _: NoArgs| Ok(panel_state(browser))),
        ),
        (
            "set_panel_collapsed",
            command_handler(&browser, |browser, args: PanelCollapsedArgs| {
                set_panel_collapsed(browser, args.collapsed);
                Ok(())
            }),
        ),
        (
            "toggle_section",
            command_handler(&browser, |browser, args: SectionArgs| {
                toggle_section(browser, args.section)
            }),
        ),
        (
            "debug_log",
            command_handler(&browser, |browser, args: DebugLogArgs| {
                Ok(debug_log(browser, args.since))
            }),
        ),
        (
            "status",
            command_handler(&browser, |browser, _: NoArgs| Ok(status(browser))),
        ),
        (
            "user_agent",
            command_handler(&browser, |browser, _: NoArgs| Ok(user_agent(browser))),
        ),
        (
            "set_user_agent_spoofing",
            command_handler(&browser, |browser, args: UserAgentSpoofingArgs| {
                Ok(set_user_agent_spoofing(browser, args.spoofing))
            }),
        ),
        (
            "cookie_usage",
            command_handler(&browser, |browser, _: NoArgs| Ok(cookie_usage(browser))),
        ),
        (
            "prune_cookie_domain",
            command_handler(&browser, |browser, args: PruneCookieDomainArgs| {
                prune_cookie_domain(browser, args.domain)
            }),
        ),
        (
            "diagnostics",
            command_handler(&browser, |_, _: NoArgs| Ok(diagnostics())),
        ),
        (
            "set_diagnostics",
            command_handler(&browser, |_, args: DiagnosticsArgs| {
                set_diagnostics(args.inspection, args.profiling)
            }),
        ),
    ]
}

pub fn list_tabs(browser: Arc<Browser>) -> Vec<FrontendTab> {
    browser.snapshots().0
}

pub fn active_tab_id(browser: Arc<Browser>) -> u64 {
    browser.snapshots().1
}

pub fn select_tab(browser: Arc<Browser>, id: u64) -> Result<(), String> {
    let mut state = browser.0.state.lock().unwrap();
    let dormant = state
        .records
        .record(TabId(id))
        .is_some_and(|record| record.residency == Residency::Dormant);
    let sleeping = state
        .tabs
        .iter()
        .find(|tab| tab.id == id)
        .is_some_and(|tab| {
            matches!(
                tab.life.phase,
                TabPhase::Sleeping | TabPhase::Discarding | TabPhase::RestoreFailed
            )
        });
    if !state.tabs.iter().any(|tab| tab.id == id) {
        return Err(format!("unknown tab {id}"));
    }
    state.active = id;
    drop(state);
    if sleeping {
        let _ = browser.request_wake(id);
    } else if dormant {
        browser.schedule_current(id, false);
    }
    browser.emit_state();
    Ok(())
}

pub fn open_tab(browser: Arc<Browser>, url: Option<String>) -> Result<FrontendTab, String> {
    open_tab_record(browser, url, true, PageEngine::Default)
}

/// Load a second copy while leaving the original tab selected.
#[cfg(feature = "v8")]
pub fn open_v8_comparison(browser: Arc<Browser>, url: String) -> Result<(), String> {
    let tab = open_tab_record(Arc::clone(&browser), Some(url), false, PageEngine::V8)?;
    browser.schedule_current(tab.id, false);
    Ok(())
}

pub fn open_dormant_tab(browser: Arc<Browser>, url: Option<String>) -> Result<FrontendTab, String> {
    open_tab_record(browser, url, false, PageEngine::Default)
}

fn open_tab_record(
    browser: Arc<Browser>,
    url: Option<String>,
    select: bool,
    engine: PageEngine,
) -> Result<FrontendTab, String> {
    let request = match url {
        Some(url) => request_from_input(&url).ok_or_else(|| format!("invalid URL {url}"))?,
        None => crate::nav::browser_request(Url::parse(NEW_TAB_URL).unwrap()),
    };
    let id = {
        let mut state = browser.0.state.lock().unwrap();
        let id = state.next_tab_id;
        state.records.admit(TabId(id)).map_err(str::to_owned)?;
        state.next_tab_id = id.checked_add(1).ok_or("tab-id-exhausted")?;
        state.tabs.push(TabState {
            id,
            engine,
            script_ms: None,
            script_error: None,
            mounted_generation: 0,
            mounted: None,
            history: vec![request],
            pending_navigation: None,
            current: 0,
            title: String::new(),
            loading: false,
            outcome: PageOutcome::Blank,
            consecutive_document_failures: 0,
            generation: 0,
            life: TabLife::default(),
            fetch_task: None,
            stop_pending_scripts: false,
        });
        if select {
            state.active = id;
        }
        id
    };
    if select {
        browser.schedule_current(id, false);
    } else {
        browser.emit_state();
    }
    Ok(browser
        .0
        .state
        .lock()
        .unwrap()
        .tabs
        .iter()
        .find(|tab| tab.id == id)
        .unwrap()
        .snapshot())
}

fn close_tab_locked(state: &mut BrowserState, id: u64) -> bool {
    if state.tabs.len() == 1 {
        let Some(tab) = state.tabs.first_mut() else {
            return false;
        };
        if tab.id != id {
            return false;
        }
        let blank = crate::nav::browser_request(Url::parse("about:blank").unwrap());
        tab.script_ms = None;
        tab.script_error = None;
        tab.mounted_generation = 0;
        tab.mounted = None;
        tab.history = vec![blank];
        tab.pending_navigation = None;
        tab.current = 0;
        tab.title.clear();
        tab.loading = false;
        tab.outcome = PageOutcome::Blank;
        tab.consecutive_document_failures = 0;
        tab.generation = tab
            .generation
            .checked_add(1)
            .expect("document generation exhausted");
        tab.life = TabLife::default();
        state.active = id;
        return true;
    }
    let Some(index) = state.tabs.iter().position(|tab| tab.id == id) else {
        return false;
    };
    state.tabs.remove(index);
    state.records.remove(TabId(id));
    if state.active == id {
        state.active = state.tabs[index.min(state.tabs.len() - 1)].id;
    }
    true
}

pub fn close_tab(browser: Arc<Browser>, id: u64) {
    let (closed, reset_single) = {
        let mut state = browser.0.state.lock().unwrap();
        let was_single = state.tabs.len() == 1;
        let closed = close_tab_locked(&mut state, id);
        (closed, closed && was_single)
    };
    if closed {
        let active = browser.0.state.lock().unwrap().active;
        if reset_single {
            browser.schedule_current(active, false);
        }
        let _ = select_tab(Arc::clone(&browser), active);
        browser.wake_document();
    }
}

pub fn close_active_tab(browser: Arc<Browser>) {
    let (closed, reset_single) = {
        let mut state = browser.0.state.lock().unwrap();
        let id = state.active;
        let was_single = state.tabs.len() == 1;
        let closed = close_tab_locked(&mut state, id);
        (closed, closed && was_single)
    };
    if closed {
        let active = browser.0.state.lock().unwrap().active;
        if reset_single {
            browser.schedule_current(active, false);
        }
        let _ = select_tab(Arc::clone(&browser), active);
        browser.wake_document();
    }
}

pub fn navigate(browser: Arc<Browser>, id: u64, input: String) -> bool {
    crate::nav::request_from_address_bar(&input)
        .is_some_and(|request| browser.navigate_request(id, request))
}

pub fn go_back(browser: Arc<Browser>, id: u64) {
    let moved = {
        let mut state = browser.0.state.lock().unwrap();
        state
            .tabs
            .iter_mut()
            .find(|tab| tab.id == id)
            .is_some_and(|tab| {
                let cancelled_pending = tab.pending_navigation.take().is_some();
                if tab.current == 0 {
                    cancelled_pending
                } else {
                    tab.current -= 1;
                    tab.title.clear();
                    tab.life.phase = TabPhase::Active;
                    tab.life.reason = "";
                    true
                }
            })
    };
    if moved {
        browser.schedule_current(id, false);
    }
}

pub fn go_forward(browser: Arc<Browser>, id: u64) {
    let moved = {
        let mut state = browser.0.state.lock().unwrap();
        state
            .tabs
            .iter_mut()
            .find(|tab| tab.id == id)
            .is_some_and(|tab| {
                let cancelled_pending = tab.pending_navigation.take().is_some();
                if tab.current + 1 >= tab.history.len() {
                    cancelled_pending
                } else {
                    tab.current += 1;
                    tab.title.clear();
                    tab.life.phase = TabPhase::Active;
                    tab.life.reason = "";
                    true
                }
            })
    };
    if moved {
        browser.schedule_current(id, false);
    }
}

pub fn sleep_tab(browser: Arc<Browser>, id: u64) -> Result<(), String> {
    browser.request_sleep(id)
}

pub fn wake_tab(browser: Arc<Browser>, id: u64) -> Result<(), String> {
    browser.request_wake(id)
}

pub fn reload(browser: Arc<Browser>, id: u64) {
    let sleeping = browser
        .0
        .state
        .lock()
        .unwrap()
        .tabs
        .iter()
        .find(|tab| tab.id == id)
        .is_some_and(|tab| {
            matches!(
                tab.life.phase,
                TabPhase::Sleeping | TabPhase::Discarding | TabPhase::RestoreFailed
            )
        });
    if sleeping {
        let _ = browser.request_wake(id);
    } else {
        browser.schedule_current(id, true);
    }
}

pub fn stop(browser: Arc<Browser>, id: u64) {
    let changed = {
        let mut state = browser.0.state.lock().unwrap();
        state
            .tabs
            .iter_mut()
            .find(|tab| tab.id == id)
            .is_some_and(|tab| {
                let was_loading = tab.loading
                    || tab.pending_navigation.is_some()
                    || tab.fetch_task.is_some();
                tab.generation = tab
                    .generation
                    .checked_add(1)
                    .expect("document generation exhausted");
                tab.life.cancel_deadline();
                tab.life.cancel_restore();
                if let Some(task) = tab.fetch_task.take() {
                    task.cancel();
                }
                if let Some(signal) = tab.life.load_signal.take() {
                    blitz_traits::net::AbortController { signal }.abort();
                }
                if let Some(mounted) = tab.mounted.as_ref() {
                    blitz_traits::net::AbortController {
                        signal: mounted.page_signal.clone(),
                    }
                    .abort();
                    tab.stop_pending_scripts = true;
                }
                tab.pending_navigation = None;
                tab.loading = false;
                was_loading || tab.stop_pending_scripts
            })
    };
    if changed {
        browser.wake_document();
        browser.emit_state();
    }
}

pub fn panel_state(browser: Arc<Browser>) -> PanelState {
    browser.snapshots().2
}

pub fn set_panel_collapsed(browser: Arc<Browser>, collapsed: bool) {
    browser.0.state.lock().unwrap().panel.collapsed = collapsed;
    browser.emit_state();
}

pub fn toggle_section(browser: Arc<Browser>, section: String) -> Result<(), String> {
    let mut state = browser.0.state.lock().unwrap();
    let value = match section.as_str() {
        "page" => &mut state.panel.sections.page,
        "history" => &mut state.panel.sections.history,
        "network" => &mut state.panel.sections.network,
        "console" => &mut state.panel.sections.console,
        "debugging" => &mut state.panel.sections.debugging,
        _ => return Err(format!("unknown panel section {section}")),
    };
    *value = !*value;
    drop(state);
    browser.emit_state();
    Ok(())
}

/// Everything the panel has not seen yet.
///
/// A pull as well as the `debug-entry` push, so a window that opens the panel
/// after a page has already loaded still sees what happened, and so a dropped
/// event cannot leave the panel permanently behind.
pub fn debug_log(browser: Arc<Browser>, since: Option<u64>) -> Vec<DebugEntry> {
    browser.0.log.lock().unwrap().since(since)
}

pub fn status(browser: Arc<Browser>) -> StatusReadout {
    browser.snapshots().3
}

/// The browser identity applied to new document and subresource requests.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserAgentState {
    spoofing: bool,
    locked: bool,
    user_agent: String,
}

#[derive(Clone, Copy, Serialize, serde::Deserialize)]
pub struct StoredUserAgent {
    #[serde(default = "default_spoofing")]
    pub spoofing: bool,
}

const fn default_spoofing() -> bool {
    true
}

impl Default for StoredUserAgent {
    fn default() -> Self {
        Self { spoofing: true }
    }
}

fn user_agent_path() -> Option<std::path::PathBuf> {
    Some(crate::cookie_store::profile_directory().join("user-agent.json"))
}

pub fn stored_user_agent() -> StoredUserAgent {
    user_agent_path()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn store_user_agent(value: StoredUserAgent) {
    let Some(path) = user_agent_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(encoded) = serde_json::to_vec_pretty(&value) {
        let _ = std::fs::write(path, encoded);
    }
}

fn user_agent_state(browser: &Browser) -> UserAgentState {
    let spoofing = *browser.0.user_agent_spoofing.lock().unwrap();
    UserAgentState {
        spoofing,
        locked: crate::identity::environment_override_is_set(),
        user_agent: crate::identity::user_agent_for_spoofing(spoofing),
    }
}

pub fn user_agent(browser: Arc<Browser>) -> UserAgentState {
    user_agent_state(&browser)
}

/// Apply the compatibility identity immediately and reload the active tab.
///
/// Changing identity replaces the network provider while retaining the
/// profile cookie jar and cache. The current document keeps the provider it
/// was created with; reloading makes the visible page and every subresource
/// agree on the new identity.
pub fn set_user_agent_spoofing(browser: Arc<Browser>, spoofing: bool) -> UserAgentState {
    if crate::identity::environment_override_is_set() {
        return user_agent_state(&browser);
    }
    *browser.0.user_agent_spoofing.lock().unwrap() = spoofing;
    let net = browser.net();
    let cookies = net.cookie_store();
    let cache = net.http_cache();
    *browser.0.net.lock().unwrap() = Arc::new(NetProvider::with_user_agent_cookies_and_cache(
        Some(browser.net_waker()),
        &crate::identity::user_agent_for_spoofing(spoofing),
        cookies,
        cache,
    ));
    store_user_agent(StoredUserAgent { spoofing });
    let active = browser.snapshots().1;
    browser.schedule_current(active, true);
    user_agent_state(&browser)
}

pub fn cookie_usage(browser: Arc<Browser>) -> Vec<crate::cookie_store::DomainCookieUsage> {
    browser.net().cookie_store().usage_by_domain()
}

pub fn prune_cookie_domain(browser: Arc<Browser>, domain: String) -> Result<usize, String> {
    browser
        .net()
        .cookie_store()
        .prune_domain(&domain)
        .map_err(|error| error.to_string())
}

/// What the diagnostics switches are actually doing right now.
///
/// Read back from the runtime rather than from anything this process
/// remembers. The runtime refuses deep profiling while inspection is off, so a
/// window that reported the requested pair could show profiling on while
/// nothing was being collected.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsState {
    /// The local inspection and agent-control socket is listening.
    inspection: bool,
    /// Intrusive performance collection is running.
    profiling: bool,
    /// `CHUZZ_CONTROL` was set, so the environment decides and the window
    /// must not pretend otherwise.
    locked: bool,
}

/// Whether the environment forced the diagnostics plane on for this run.
///
/// Kept as an override rather than replaced by the setting: scripts and the
/// acceptance run start the browser with `CHUZZ_CONTROL=1` and must get a
/// socket regardless of what a previous session happened to store.
pub fn diagnostics_locked() -> bool {
    matches!(
        std::env::var("CHUZZ_CONTROL").ok().as_deref(),
        Some("1") | Some("true") | Some("on")
    )
}

fn diagnostics_now() -> DiagnosticsState {
    DiagnosticsState {
        inspection: izumo::agent_control_enabled(),
        profiling: izumo::deep_profiling_enabled(),
        locked: diagnostics_locked(),
    }
}

/// Where the diagnostics choice is kept between runs.
///
/// Rust rather than the window's `localStorage`: that is an in-memory shim in
/// the Blitz document, so a setting stored there is forgotten on quit. A switch
/// that silently forgets itself is worse than no switch, because the answer to
/// "is the socket open?" would then depend on something the window cannot see.
fn diagnostics_path() -> Option<std::path::PathBuf> {
    Some(crate::cookie_store::profile_directory().join("diagnostics.json"))
}

#[derive(Clone, Copy, Default, Serialize, serde::Deserialize)]
pub struct StoredDiagnostics {
    #[serde(default)]
    pub inspection: bool,
    #[serde(default)]
    pub profiling: bool,
}

/// What was chosen last time. Absent, unreadable, malformed, or inconsistent
/// settings all mean "off", which is the safe answer for a socket switch.
pub fn stored_diagnostics() -> StoredDiagnostics {
    diagnostics_path()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<StoredDiagnostics>(&bytes).ok())
        .filter(|value| !value.profiling || value.inspection)
        .unwrap_or_default()
}

fn store_diagnostics(value: StoredDiagnostics) {
    let Some(path) = diagnostics_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(encoded) = serde_json::to_vec_pretty(&value) {
        let _ = std::fs::write(path, encoded);
    }
}

pub fn diagnostics() -> DiagnosticsState {
    diagnostics_now()
}

/// Turn the inspection plane and deep profiling on or off, now.
///
/// Both are live switches: enabling inspection binds the control socket and
/// disabling it unbinds and removes the descriptor, so turning this off in
/// Settings actually closes the door rather than hiding the button for it.
pub fn set_diagnostics(inspection: bool, profiling: bool) -> Result<DiagnosticsState, String> {
    if diagnostics_locked() {
        // Report the truth instead of failing: the switch is simply not the
        // authority this run, and the window shows it as held by the
        // environment.
        return Ok(diagnostics_now());
    }
    if profiling && !inspection {
        return Err("profiling requires inspection to be enabled".to_owned());
    }
    izumo::apply_runtime_debug_options(izumo::RuntimeDebugOptions {
        inspection_and_agent_control: inspection,
        deep_intrusive_profiling: profiling,
    })
    .map_err(|error| format!("could not apply the diagnostics settings: {error}"))?;
    // Written after the runtime accepted it, so a refused change is not
    // remembered as though it had taken.
    store_diagnostics(StoredDiagnostics {
        inspection,
        profiling,
    });
    Ok(diagnostics_now())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The browser's own pages have to be legible on their own.
    ///
    /// They declare no colours, so they took the engine's default black text
    /// and transparent background, over a viewport the shell paints with the
    /// dark theme surface. `view-source:` produced a document that was fetched,
    /// parsed, laid out and painted, and looked like a black rectangle. It was
    /// reported as the source not showing, which is exactly what it looked
    /// like.
    #[test]
    fn the_pages_the_browser_writes_carry_their_own_colours() {
        for html in [
            error_html("something went wrong"),
            source_html("<b>hi</b>"),
            EMPTY_HTML.to_owned(),
        ] {
            assert!(
                html.contains("background:#f6f6f7") && html.contains("color:#16181d"),
                "an internal page with no colours of its own is invisible on a dark \
                 viewport: {html}"
            );
        }
    }

    /// Source is shown, never re-serialised.
    #[test]
    fn source_is_escaped_rather_than_rendered() {
        let html = source_html("<script>alert(1)</script>& <b>");
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;&amp; &lt;b&gt;"));
        assert!(
            !html.contains("<script>alert"),
            "view source must not be able to run what it is showing"
        );
    }

    /// The five names the tab indicator draws, and the order that decides
    /// which one a page with several problems gets.
    ///
    /// The names are a contract with `types/index.ts`: the dot's colour is
    /// looked up by this string, and a rename on either side turns every tab
    /// grey with nothing to say it happened.
    #[test]
    fn an_outcome_reports_the_worst_thing_that_happened() {
        assert_eq!(PageOutcome::Blank.name(), "blank");
        assert_eq!(PageOutcome::Ready.name(), "ready");
        assert_eq!(PageOutcome::Warning.name(), "warning");
        assert_eq!(PageOutcome::Error.name(), "error");

        // `max` is how a load accumulates: the document arriving sets the
        // floor at Ready, and each thing that failed after that can only raise
        // it. A page whose scripts 404'd must not report Ready because the
        // HTML was fine.
        assert_eq!(
            PageOutcome::Ready.max(PageOutcome::Warning),
            PageOutcome::Warning
        );
        assert_eq!(
            PageOutcome::Warning.max(PageOutcome::Ready),
            PageOutcome::Warning
        );
        assert_eq!(
            PageOutcome::Warning.max(PageOutcome::Error),
            PageOutcome::Error
        );
        assert!(
            PageOutcome::Blank < PageOutcome::Ready,
            "an untouched tab must not outrank a loaded one, or a new tab \
             would go green"
        );
    }

    /// A tab that is loading says so, whatever it used to be.
    ///
    /// Without this, navigating from a working page to a broken one shows the
    /// old page's green against the new page's address for the whole fetch,
    /// which is the one moment the indicator is being watched.
    #[test]
    fn loading_outranks_the_previous_outcome() {
        let mut tab = TabState {
            id: 0,
            engine: PageEngine::Default,
            script_ms: None,
            script_error: None,
            mounted_generation: 0,
            mounted: None,
            history: vec![Request::get(Url::parse("https://example.com/").unwrap())],
            pending_navigation: None,
            current: 0,
            title: String::new(),
            loading: true,
            outcome: PageOutcome::Ready,
            consecutive_document_failures: 0,
            generation: 0,
            life: TabLife::default(),
            fetch_task: None,
            stop_pending_scripts: false,
        };
        assert_eq!(tab.snapshot().status, "loading");
        tab.loading = false;
        assert_eq!(tab.snapshot().status, "ready");
        tab.outcome = PageOutcome::Error;
        assert_eq!(tab.snapshot().status, "error");
    }

    /// Anything but an explicit `true` has to mean "closed".
    ///
    /// This switch opens a socket that lets any local process drive the window,
    /// so every way of failing to read the setting — truncated file, an older
    /// shape, a hand-edit — must land on off. A `Default` that fell the other
    /// way would open the socket on exactly the runs where something already
    /// went wrong.
    #[test]
    fn an_unreadable_diagnostics_record_means_off() {
        for raw in [
            "{}",
            r#"{"profiling":true}"#,
            r#"{"inspection":null}"#,
            r#"{"inspection":"true"}"#,
            "",
            "not json at all",
        ] {
            let stored: StoredDiagnostics = serde_json::from_str(raw).unwrap_or_default();
            assert!(
                !stored.inspection,
                "{raw:?} must not open the inspection socket"
            );
        }
        let stored: StoredDiagnostics = serde_json::from_str(r#"{"inspection":true}"#).unwrap();
        assert!(stored.inspection, "an explicit true is still honoured");
    }

    /// A reload has to ask the network, not the cache.
    ///
    /// This replaces a test that lived on the old loader, where a wrapping
    /// provider stamped `no-cache` on *every* request a reloaded document made.
    /// That guarantee is gone: `fetch_page` stamps the document request and each
    /// prefetched script, and anything the document goes on to fetch for itself
    /// once attached — stylesheets, images, fonts — is served under the ordinary
    /// policy. Reloading a page whose HTML is unchanged but whose CSS moved will
    /// still show the old CSS. Worth knowing before someone debugs it twice.
    #[test]
    fn a_reload_asks_the_network_for_the_document() {
        let mut request = Request::get(Url::parse("https://example.com/").unwrap());
        assert!(
            request
                .headers
                .get(blitz_traits::net::http::header::CACHE_CONTROL)
                .is_none(),
            "an ordinary navigation carries no cache directive"
        );

        revalidate(&mut request);

        assert_eq!(
            request
                .headers
                .get(blitz_traits::net::http::header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-cache")
        );
    }

    /// What you read has to be what arrived. For a page whose whole claim is
    /// "there is no script here", a source view that re-serialised a parsed
    /// tree would be answering a different question.
    #[test]
    fn view_source_shows_the_bytes_verbatim() {
        let page = r##"<div id="root"><p>fallback</p></div>
<script type="application/javascript" src="/demo.js" defer></script>"##;
        let shown = source_html(page);

        // The tag survives, escaped, so a reader can see there is exactly one
        // script and what type it is.
        assert!(shown.contains("&lt;script type=\"application/javascript\""));
        assert!(shown.contains("src=\"/demo.js\" defer&gt;"));

        // Escaped, not executed or parsed away.
        assert!(
            !shown.contains("<div id=\"root\">"),
            "the source was interpolated as markup instead of escaped"
        );
        assert!(shown.contains("&lt;div id=\"root\"&gt;"));

        // Ampersands first, or `&lt;` would come back out as `&amp;lt;`.
        assert_eq!(
            source_html("a & b < c").matches("&amp;").count(),
            1,
            "escaping order mangles ampersands"
        );
    }

    #[test]
    fn browser_starts_with_one_blank_tab() {
        let browser = Browser::new(None);
        let (tabs, active, _, status) = browser.snapshots();
        assert_eq!(tabs.len(), 1);
        assert_eq!(active, 0);
        assert_eq!(status.url, NEW_TAB_URL);
    }

    #[cfg(feature = "v8")]
    #[test]
    fn comparison_choice_is_per_tab() {
        let url = Url::parse("chuzz:compare").unwrap();
        let browser = Arc::new(Browser::new(Some(url.clone())));
        let second = open_tab_record(
            browser.clone(),
            Some(url.to_string()),
            false,
            PageEngine::V8,
        )
        .unwrap();
        let (tabs, active, _, _) = browser.snapshots();
        assert_eq!(active, 0);
        assert_eq!(tabs[0].url, second.url);
        assert_eq!(
            tabs[0].engine,
            Some(if cfg!(feature = "ekojit") {
                "Ekojit"
            } else {
                "Blitz"
            })
        );
        assert_eq!(second.engine, Some("V8"));
        assert_eq!(serde_json::to_value(&tabs[1]).unwrap()["engine"], "V8");
    }
}
