//! Engine-neutral owner for one parsed page and its native runtime host.
//!
//! The default is Blitz or the local Ekojit adapter. Explicit comparison tabs
//! select their own factory independently of the process default.

use std::cell::{Ref, RefMut};
use std::sync::{Arc, OnceLock};
use std::task::Context;

use blitz_dom::{DocGuard, DocGuardMut, Document, DocumentConfig, NodeId};
use blitz_traits::events::{BlitzPointerEvent, DomEvent, UiEvent};

#[cfg(feature = "ekojit")]
use crate::page_native_driver::default_page_runtime_factory;
#[cfg(not(feature = "ekojit"))]
use crate::page_public_driver::default_page_runtime_factory;
use crate::page_script_host::ChuzzPageRuntimeHost;
use crate::script_host::{HostError, HostInstallContext};

pub(crate) fn poll_phase<T>(phase: &'static str, run: impl FnOnce() -> T) -> T {
    let _profile = crate::profile::scope(crate::profile::Kind::Frame, phase);
    #[cfg(feature = "capture")]
    {
        crate::serve::poll_phase(phase, run)
    }
    #[cfg(not(feature = "capture"))]
    {
        run()
    }
}

pub use blitz_script::{DiagnosticBatch as PageDiagnosticBatch, DiagnosticEntry as PageDiagnostic};

/// Native Ekojit counters and the receipts emitted by this page realm.
#[derive(Clone, Debug)]
pub struct PageNativeMetrics {
    pub compilations: u64,
    pub native_entries: u64,
    pub receipts: Vec<PageNativeReceipt>,
}

/// Cumulative numeric counters and exclusive timings for an opted-in realm.
#[cfg(feature = "capture")]
pub struct PageNativePhaseProfile {
    pub compilations: u64,
    pub native_entries: u64,
    pub resource_checks: u64,
    pub counts: [u64; 3],
    pub exclusive_ns: [u64; 9],
    pub compiler_ns: [u64; 16],
    pub artifact_hits: u64,
    pub dispatch_counts: [u64; 6],
    pub helper_dispatch_histogram: Vec<[u64; 2]>,
    pub builtin_dispatch_histogram: Vec<(String, u64)>,
    pub constant_helper_dispatches: [u64; 7],
    pub dispatch_routes: [u64; 14],
}

/// A guest-independent summary of one native source activation.
#[derive(Clone, Debug)]
pub struct PageNativeReceipt {
    pub source_url: String,
    pub backend: String,
    pub entry_abi: String,
    pub native_entries: u64,
    pub host_calls: u64,
    pub code_bytes: usize,
}

/// Engine-neutral operations required from a real page runtime.
///
/// The implementation owns the parsed document and the exact host supplied
/// during construction. Its poll methods must poll both guest work and
/// `ChuzzPageRuntimeHost` work. Event methods must preserve targeted delivery,
/// bubbling, cancellation, native defaults, and pointer hover ordering.
pub trait PageRuntimeDriver:
    blitz_dom::Document + blitz_control_protocol::ControlScriptBackend
{
    fn host(&self) -> Ref<'_, ChuzzPageRuntimeHost>;
    fn host_mut(&mut self) -> RefMut<'_, ChuzzPageRuntimeHost>;

    #[cfg(feature = "gui")]
    fn application_host(&self) -> Arc<dyn izumo::DocumentHost>;

    #[cfg(feature = "gui")]
    fn defer_named_script(&mut self, source: Arc<str>, name: Arc<str>);

    /// Set the engine's initial author-script allowance before startup code runs.
    /// Backends without an equivalent native policy must reject this explicitly.
    fn set_initial_script_budget(&mut self, _budget: std::time::Duration) -> Result<(), String> {
        Err(String::from(
            "page runtime does not support an initial script budget",
        ))
    }
    fn set_was_discarded(&mut self, discarded: bool);
    fn begin_restore(&mut self, budget: std::time::Duration);
    fn execute_scripts(&mut self) -> Result<(), String>;
    fn eval(&mut self, source: &str) -> Result<(), String>;
    fn eval_named(&mut self, source: &str, name: &str) -> Result<(), String>;
    fn eval_json(&mut self, source: &str) -> Result<serde_json::Value, String>;
    fn has_pending_jobs(&self) -> bool;
    fn pending_task_count(&self) -> u64;
    fn report_runtime_error(&mut self, error: String);

    /// The terminal failure that makes this realm refuse every further
    /// activation, read without running guest code. `None` while script can
    /// still run, including after a recoverable deadline.
    fn terminated_realm(&mut self) -> Option<String> {
        None
    }

    fn native_metrics(&self) -> Option<PageNativeMetrics> {
        None
    }

    #[cfg(feature = "capture")]
    fn enable_native_profiling(&mut self) {}

    #[cfg(feature = "capture")]
    fn native_phase_profile(&self) -> Option<PageNativePhaseProfile> {
        None
    }

    /// Dispatch a named event through the backend's event implementation.
    fn dispatch_node_event(&mut self, node: NodeId, name: &str) -> Result<bool, String>;

    /// Return records newer than each independent cursor.
    fn diagnostic_batch(
        &mut self,
        console_after: u64,
        errors_after: u64,
        limit: usize,
    ) -> Result<PageDiagnosticBatch, String>;

    /// Seed storage before document scripts execute.
    fn seed_session(&mut self, entries: &[(String, String)]) -> Result<(), String> {
        self.host_mut()
            .seed_session(entries)
            .map_err(format_host_error)
    }

    /// Capture the host's session state using the caller's storage budget.
    fn capture_session(
        &self,
        budget: &Arc<crate::tab_stash::SleepingBudget>,
    ) -> Result<Option<Arc<crate::tab_stash::SessionBucket>>, String> {
        self.host()
            .capture_session(budget)
            .map_err(format_host_error)
    }

    /// Whether all speculatively preloaded scripts have finished downloading.
    fn preloads_ready(&self) -> bool {
        true
    }

    /// Allow the backend to perform its normal poll, including host callbacks.
    fn poll_runtime(&mut self, context: Option<Context>) -> Result<bool, String>;

    /// Drain immediately runnable work according to the backend's settle policy.
    fn poll_runtime_for_settle(
        &mut self,
        context: Option<Context>,
        run_timers: bool,
    ) -> Result<bool, String>;

    fn next_timer_deadline_ns(&self) -> Option<u64> {
        self.host().next_timer_deadline_ns()
    }
}

/// Factory for a real engine-bound page runtime.
///
/// The supplied host must be the host used by the guest's bindings and
/// callbacks. Returning an error drops the host and any partially created
/// runtime.
pub type PageRuntimeFactory = fn(
    Arc<str>,
    DocumentConfig,
    ChuzzPageRuntimeHost,
) -> Result<Box<dyn PageRuntimeDriver>, String>;

static PAGE_RUNTIME_FACTORY: OnceLock<PageRuntimeFactory> = OnceLock::new();

/// Parses `<iframe>` documents as pages with their own script realm, in the
/// browsing context the parent names by the `<iframe>` node. Fragment parsing
/// goes to the plain HTML parser.
struct FrameProvider {
    net: Arc<crate::document_loader::NetProvider>,
    deadline: std::time::Duration,
    wake: crate::net_bridge::PageWake,
    parent: u64,
    engine: PageEngine,
}

impl blitz_dom::HtmlParserProvider for FrameProvider {
    fn parse_inner_html<'m, 'doc>(
        &self,
        mutr: &'m mut blitz_dom::DocumentMutator<'doc>,
        element_id: NodeId,
        html: &str,
    ) {
        blitz_html::HtmlProvider.parse_inner_html(mutr, element_id, html);
    }

    fn parse_fragment<'m, 'doc>(
        &self,
        mutr: &'m mut blitz_dom::DocumentMutator<'doc>,
        element_id: NodeId,
        html: &str,
        allow_declarative_shadow_roots: bool,
    ) {
        blitz_html::HtmlProvider.parse_fragment(
            mutr,
            element_id,
            html,
            allow_declarative_shadow_roots,
        );
    }

    fn parse_document(&self, html: &str, config: DocumentConfig) -> Box<dyn Document> {
        let base = config
            .base_url
            .as_deref()
            .and_then(|base| url::Url::parse(base).ok());
        let net = match &base {
            Some(base) => Arc::new(self.net.for_child(base.clone())),
            None => Arc::clone(&self.net),
        };
        let frame = config
            .iframe_owner
            .map(|node| crate::webapi::frames::FrameSlot::child(self.parent, node.as_u64()));
        let name = config.iframe_name.clone().unwrap_or_default();
        if let Some(frame) = frame {
            crate::webapi::frames::set_name(frame.context, &name);
        }
        let host_config = HostInstallContext {
            net,
            base,
            deadline: self.deadline,
            wake: self.wake.fork(),
            lifetime: blitz_dom::release::Teardown::new(),
            signal: config.abort_signal.clone().unwrap_or_default(),
            session_backing: None,
            frame,
        };
        match PageDocument::from_html_for_engine(Arc::from(html), config, host_config, self.engine)
        {
            Ok(mut page) => {
                // The frame's window.name starts as its iframe's name attribute.
                // Skip the eval when empty since window.name defaults to "".
                if !name.is_empty() {
                    let name = serde_json::to_string(&name).unwrap_or_else(|_| "\"\"".to_owned());
                    if let Err(error) = page.eval(&format!("window.name = {name};")) {
                        eprintln!("frame name error: {error}");
                    }
                }
                if let Err(error) = page.execute_scripts() {
                    eprintln!("frame script error: {error}");
                }
                Box::new(page)
            }
            Err(error) => {
                eprintln!("frame document error: {error}");
                Box::new(blitz_dom::PlainDocument(blitz_dom::BaseDocument::new(
                    DocumentConfig::default(),
                )))
            }
        }
    }
}

/// Register the default page backend for this process.
pub fn register_page_runtime_factory(factory: PageRuntimeFactory) -> Result<(), String> {
    PAGE_RUNTIME_FACTORY
        .set(factory)
        .map_err(|_| String::from("a page runtime factory is already registered"))
}

/// A parsed page and the driver and native host that share its realm.
pub struct PageDocument {
    driver: Box<dyn PageRuntimeDriver>,
    pending_execute_scripts: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PageEngine {
    #[default]
    Default,
    #[cfg(feature = "v8")]
    V8,
}

impl PageEngine {
    #[cfg(feature = "gui")]
    pub(crate) fn label(self) -> &'static str {
        match self {
            #[cfg(feature = "v8")]
            Self::V8 => "V8",
            Self::Default if PAGE_RUNTIME_FACTORY.get().is_some() => "Custom",
            Self::Default if cfg!(feature = "ekojit") => "Ekojit",
            Self::Default => "Blitz",
        }
    }
    pub(crate) fn from_env() -> Self {
        #[cfg(feature = "v8")]
        if std::env::var("CHUZZ_PAGE_ENGINE")
            .ok()
            .is_some_and(|v| v.eq_ignore_ascii_case("v8"))
        {
            return Self::V8;
        }
        Self::Default
    }
}

impl PageDocument {
    #[cfg(any(feature = "gui", test))]
    pub(crate) fn driver_any(&self) -> &dyn std::any::Any {
        self.driver.as_ref()
    }

    #[cfg(any(feature = "gui", test))]
    pub(crate) fn driver_any_mut(&mut self) -> &mut dyn std::any::Any {
        self.driver.as_mut()
    }
    /// Construct a page using an explicitly registered backend, or the
    /// build default when no override has been registered.
    pub fn from_html(
        html: Arc<str>,
        document_config: DocumentConfig,
        host_config: HostInstallContext,
    ) -> Result<Self, String> {
        Self::from_html_for_engine(html, document_config, host_config, PageEngine::from_env())
    }

    pub(crate) fn from_html_for_engine(
        html: Arc<str>,
        mut document_config: DocumentConfig,
        mut host_config: HostInstallContext,
        engine: PageEngine,
    ) -> Result<Self, String> {
        let _profile = crate::profile::scope(crate::profile::Kind::Load, "rust.page.construct");
        if matches!(
            host_config.net.initiator(),
            blitz_traits::net::Initiator::Unknown
        ) && let Some(base) = host_config.base.clone()
        {
            host_config.net = Arc::new(
                host_config
                    .net
                    .for_document(base, &blitz_traits::net::Initiator::Unknown),
            );
        }
        document_config.teardown = Some(Arc::clone(&host_config.lifetime));
        document_config.abort_signal = Some(host_config.signal.clone());
        if document_config.net_provider.is_none() {
            document_config.net_provider = Some(Arc::clone(&host_config.net) as _);
        }
        if document_config.font_ctx.is_none() {
            document_config.defer_system_fonts = true;
        }
        let frame = *host_config
            .frame
            .get_or_insert_with(crate::webapi::frames::FrameSlot::top);
        // Iframes become pages of their own, in this page's frame tree.
        document_config.html_parser_provider = Some(Arc::new(FrameProvider {
            net: Arc::clone(&host_config.net),
            deadline: host_config.deadline,
            wake: host_config.wake.clone(),
            parent: frame.context,
            engine,
        }));
        let factory: PageRuntimeFactory = match engine {
            #[cfg(feature = "v8")]
            PageEngine::V8 => crate::page_public_driver::v8_factory,
            PageEngine::Default => PAGE_RUNTIME_FACTORY
                .get()
                .copied()
                .unwrap_or(default_page_runtime_factory),
        };
        let host =
            ChuzzPageRuntimeHost::new_page_script_host(host_config).map_err(format_host_error)?;
        Ok(Self {
            driver: factory(html, document_config, host)?,
            pending_execute_scripts: false,
        })
    }

    /// Construct a page and seed session storage before its scripts execute.
    pub fn from_html_with_session(
        html: Arc<str>,
        document_config: DocumentConfig,
        host_config: HostInstallContext,
        session: &[(String, String)],
    ) -> Result<Self, String> {
        let mut page = Self::from_html(html, document_config, host_config)?;
        page.driver.seed_session(session)?;
        Ok(page)
    }

    pub fn host(&self) -> Ref<'_, ChuzzPageRuntimeHost> {
        self.driver.host()
    }

    pub fn host_mut(&mut self) -> RefMut<'_, ChuzzPageRuntimeHost> {
        self.driver.host_mut()
    }

    #[cfg(feature = "gui")]
    pub fn application_host(&self) -> Arc<dyn izumo::DocumentHost> {
        self.driver.application_host()
    }

    #[cfg(feature = "gui")]
    pub(crate) fn defer_named_script(&mut self, source: Arc<str>, name: Arc<str>) {
        self.driver.defer_named_script(source, name);
    }

    pub fn set_initial_script_budget(&mut self, budget: std::time::Duration) -> Result<(), String> {
        self.driver.set_initial_script_budget(budget)
    }

    pub fn set_was_discarded(&mut self, discarded: bool) {
        self.driver.set_was_discarded(discarded);
    }

    pub fn begin_restore(&mut self, budget: std::time::Duration) {
        self.driver.begin_restore(budget);
    }

    pub fn execute_scripts(&mut self) -> Result<(), String> {
        self.pending_execute_scripts = false;
        let _profile = crate::profile::scope(crate::profile::Kind::Load, "rust.page.scripts");
        self.driver.execute_scripts()
    }

    #[cfg(feature = "gui")]
    pub fn defer_execute_scripts(&mut self) {
        self.pending_execute_scripts = true;
    }

    #[cfg(feature = "gui")]
    pub fn cancel_pending_scripts(&mut self) {
        self.pending_execute_scripts = false;
    }

    pub fn eval(&mut self, source: &str) -> Result<(), String> {
        self.driver.eval(source)
    }

    pub fn eval_named(&mut self, source: &str, name: &str) -> Result<(), String> {
        self.driver.eval_named(source, name)
    }

    pub fn eval_json(&mut self, source: &str) -> Result<serde_json::Value, String> {
        self.driver.eval_json(source)
    }

    pub fn has_pending_jobs(&self) -> bool {
        self.driver.has_pending_jobs()
    }

    pub fn pending_task_count(&self) -> u64 {
        self.driver.pending_task_count()
    }

    pub fn native_metrics(&self) -> Option<PageNativeMetrics> {
        self.driver.native_metrics()
    }

    #[cfg(feature = "capture")]
    pub(crate) fn enable_native_profiling(&mut self) {
        self.driver.enable_native_profiling();
    }

    #[cfg(feature = "capture")]
    pub(crate) fn native_phase_profile(&self) -> Option<PageNativePhaseProfile> {
        self.driver.native_phase_profile()
    }

    /// The terminal failure of this document's script realm, or `None` while
    /// its script can still run. A new document never inherits it.
    pub fn terminated_realm(&mut self) -> Option<String> {
        self.driver.terminated_realm()
    }

    pub fn dispatch_node_event(&mut self, node: NodeId, name: &str) -> Result<bool, String> {
        self.driver.dispatch_node_event(node, name)
    }

    pub fn diagnostic_batch(
        &mut self,
        console_after: u64,
        errors_after: u64,
        limit: usize,
    ) -> Result<PageDiagnosticBatch, String> {
        self.driver
            .diagnostic_batch(console_after, errors_after, limit)
    }

    pub fn capture_session(
        &self,
        budget: &Arc<crate::tab_stash::SleepingBudget>,
    ) -> Result<Option<Arc<crate::tab_stash::SessionBucket>>, String> {
        self.driver.capture_session(budget)
    }

    pub fn next_timer_deadline_ns(&self) -> Option<u64> {
        self.driver.next_timer_deadline_ns()
    }
}

fn format_host_error(error: HostError) -> String {
    format!(
        "could not initialize page native host: {}: {}",
        error.name, error.message
    )
}

impl Document for PageDocument {
    fn inner(&self) -> DocGuard<'_> {
        self.driver.inner()
    }

    fn inner_mut(&mut self) -> DocGuardMut<'_> {
        self.driver.inner_mut()
    }

    fn handle_ui_event(&mut self, event: UiEvent) {
        self.driver.handle_ui_event(event);
    }

    fn poll(&mut self, context: Option<Context>) -> bool {
        let mut started_scripts = false;
        if self.pending_execute_scripts {
            if !self.driver.preloads_ready() {
                return false;
            }
            self.pending_execute_scripts = false;
            started_scripts = true;
            if let Err(error) = self.execute_scripts() {
                if std::env::var_os("CHUZZ_STDERR_LOGS").is_some() {
                    eprintln!("page script error: {error}");
                }
            }
        }
        let _profile = crate::profile::scope(crate::profile::Kind::Frame, "rust.page.poll");
        match self.driver.poll_runtime(context) {
            Ok(work) => started_scripts || work,
            Err(error) => {
                self.driver.report_runtime_error(error);
                started_scripts
            }
        }
    }

    fn poll_for_settle(&mut self, context: Option<Context>, run_timers: bool) -> bool {
        let mut started_scripts = false;
        if std::mem::take(&mut self.pending_execute_scripts) {
            started_scripts = true;
            if let Err(error) = self.execute_scripts() {
                eprintln!("page script error: {error}");
            }
        }
        let _profile = crate::profile::scope(crate::profile::Kind::Frame, "rust.page.poll_settle");
        match self.driver.poll_runtime_for_settle(context, run_timers) {
            Ok(work) => started_scripts || work,
            Err(error) => {
                self.driver.report_runtime_error(error);
                started_scripts
            }
        }
    }

    fn prepare_teardown(&mut self) {
        self.driver.prepare_teardown();
        self.driver.host_mut().teardown_page_script_host();
    }

    fn dispose(self: Box<Self>) -> Arc<blitz_dom::release::Teardown> {
        let Self { driver, .. } = *self;
        driver.dispose()
    }

    fn set_page_visible(&mut self, visible: bool) {
        self.driver.set_page_visible(visible);
    }

    fn freeze(&mut self) {
        self.driver.freeze();
    }

    fn finish_restore(&mut self) {
        self.driver.finish_restore();
    }

    fn resume(&mut self) {
        self.driver.resume();
    }
}

impl blitz_control_protocol::ControlScriptBackend for PageDocument {
    fn dispatch_dom_event(&mut self, event: DomEvent) {
        self.driver.dispatch_dom_event(event);
    }

    fn handle_pointer_move_to_node(&mut self, event: BlitzPointerEvent, node: NodeId) {
        self.driver.handle_pointer_move_to_node(event, node);
    }

    fn handle_ui_event_to_node(&mut self, event: UiEvent, node: NodeId) {
        self.driver.handle_ui_event_to_node(event, node);
    }

    fn script_metrics(&self) -> Option<blitz_control_protocol::ScriptMetrics> {
        self.driver.script_metrics()
    }
}
