//! Experimental comparison realm. One isolate per document, no Chrome process.
use blitz_dom::{BaseDocument, LocalName, NodeId, node::NodeFlags};
use blitz_dom_api::{document, element, node};
use blitz_script::ScriptFetcher;
use serde_json::Value;
use std::sync::Once;
use std::time::{Duration, Instant};

scoped_tls_hkt::scoped_thread_local!(static mut DOM: BaseDocument);

pub(super) struct Realm {
    // Drop the persistent context before the isolate.
    context: v8::Global<v8::Context>,
    isolate: v8::SharedIsolate,
    pub budget: Duration,
    stopped: bool,
}

fn operation(
    doc: &mut BaseDocument,
    op: &str,
    key: &str,
    a: &str,
    b: &str,
) -> Result<Option<String>, String> {
    let handle = |s: &str| {
        s.parse::<u64>()
            .ok()
            .map(NodeId::from_u64)
            .filter(|id| doc.get_node(*id).is_some())
            .ok_or("unknown DOM node")
    };
    let id = |node: NodeId| node.as_u64().to_string();
    let error = |e| format!("{e:?}");
    Ok(match op {
        "url" => Some(doc.url().to_string()),
        "tag" => {
            let n = handle(key)?;
            doc.get_node(n)
                .and_then(|node| node.element_data())
                .map(|el| el.name.local.as_ref().to_ascii_uppercase())
        }
        "id" => doc.get_element_by_id(a).map(id),
        "query" => document::query_selector(doc, a).map_err(error)?.map(id),
        "create" => Some(id(document::create_element(doc, a).map_err(error)?)),
        "html" => Some(element::inner_html(doc, handle(key)?).map_err(error)?),
        "setHtml" => {
            let n = handle(key)?;
            element::set_inner_html(doc, n, a).map_err(error)?;
            None
        }
        "text" => Some(node::text_content(doc, handle(key)?).map_err(error)?),
        "attr" => element::get_attribute(doc, handle(key)?, a).map_err(error)?,
        "setText" => {
            let n = handle(key)?;
            node::set_text_content(doc, n, a).map_err(error)?;
            None
        }
        "setAttr" => {
            let n = handle(key)?;
            element::set_attribute(doc, n, a, b).map_err(error)?;
            None
        }
        "append" => {
            let (n, child) = (handle(key)?, handle(a)?);
            node::append_child(doc, n, child).map_err(error)?;
            None
        }
        _ => return Err("unknown DOM operation".into()),
    })
}

fn dom(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    // Finish JS conversions before borrowing the document. A conversion can reenter JS.
    let [op, key, a, b] = [0, 1, 2, 3].map(|i| args.get(i).to_rust_string_lossy(scope));
    match DOM.with(|doc| operation(doc, &op, &key, &a, &b)) {
        Ok(Some(s)) => {
            if let Some(value) = v8::String::new(scope, &s) {
                rv.set(value.into())
            }
        }
        Ok(None) => rv.set_null(),
        Err(e) => {
            if let Some(msg) = v8::String::new(scope, &e) {
                let err = v8::Exception::error(scope, msg);
                scope.throw_exception(err);
            }
        }
    }
}

fn now(scope: &mut v8::PinScope, _: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    if let Some(origin) = scope.get_slot::<Instant>() {
        rv.set_double(origin.elapsed().as_secs_f64() * 1000.);
    }
}

impl Realm {
    pub fn new(doc: &mut BaseDocument) -> Result<Self, String> {
        static PLATFORM: Once = Once::new();
        PLATFORM.call_once(|| {
            v8::V8::initialize_platform(v8::new_default_platform(0, false).make_shared());
            v8::V8::initialize();
        });
        let owned = v8::Isolate::new(v8::CreateParams::default().heap_limits(0, 256 << 20));
        // SAFETY: freshly created on this thread, with no open handles or scopes.
        // A locker pairs enter/exit even when tabs are closed out of creation order.
        let isolate = unsafe { owned.try_into_shared() }.map_err(|e| e.to_string())?;
        let context = {
            let mut lock = isolate.lock();
            lock.set_slot(Instant::now());
            v8::scope!(let scope, &mut *lock);
            let context = v8::Context::new(scope, Default::default());
            let scope = &mut v8::ContextScope::new(scope, context);
            let global = context.global(scope);
            for (name, func) in [
                ("__dom", v8::Function::new(scope, dom)),
                ("__now", v8::Function::new(scope, now)),
            ] {
                let key = v8::String::new(scope, name).ok_or("V8 binding name")?;
                global
                    .set(scope, key.into(), func.ok_or("V8 binding")?.into())
                    .ok_or("V8 global")?;
            }
            v8::Global::new(scope, context)
        };
        let mut realm = Self {
            context,
            isolate,
            budget: Duration::from_secs(5),
            stopped: false,
        };
        realm.run(doc, include_str!("page_v8.js"), false)?;
        Ok(realm)
    }

    pub fn run(
        &mut self,
        doc: &mut BaseDocument,
        source: &str,
        json: bool,
    ) -> Result<Value, String> {
        if self.stopped {
            return Err("V8 page exceeded its execution budget".into());
        }
        let handle = self.isolate.thread_safe_handle();
        let (done, wait) = futures::channel::oneshot::channel::<()>();
        let budget = self.budget;
        let active = std::sync::Arc::new(std::sync::Mutex::new(true));
        let armed = active.clone();
        drop(nagoya::spawn(async move {
            if nagoya::timeout(budget, wait).await.is_err() {
                let mut guard = armed.lock().unwrap();
                if *guard {
                    handle.terminate_execution();
                    *guard = false;
                }
            }
        }));
        let result = DOM.set(doc, || {
            let mut lock = self.isolate.lock();
            v8::scope!(let scope, &mut *lock);
            let context = v8::Local::new(scope, &self.context);
            let scope = &mut v8::ContextScope::new(scope, context);
            v8::tc_scope!(let scope,scope);
            let src = v8::String::new(scope, source).ok_or("V8 source allocation failed")?;
            let result = v8::Script::compile(scope, src, None).and_then(|script| script.run(scope));
            if let Some(value) = result {
                if !json || value.is_undefined() {
                    return Ok(Value::Null);
                }
                if let Some(text) = v8::json::stringify(scope, value) {
                    return serde_json::from_str(&text.to_rust_string_lossy(scope))
                        .map_err(|e| e.to_string());
                }
            }
            Err(scope
                .exception()
                .map(|e| e.to_rust_string_lossy(scope))
                .unwrap_or_else(|| "V8 script terminated".into()))
        });
        let mut guard = active.lock().unwrap();
        self.stopped = !*guard;
        *guard = false;
        let _ = done.send(());
        result
    }

    pub fn execute(
        &mut self,
        doc: &mut BaseDocument,
        fetch: &impl ScriptFetcher,
    ) -> Result<(), String> {
        let mut scripts = Vec::new();
        for id in doc
            .query_selector_all("script")
            .map_err(|_| "invalid script selector")?
        {
            let Some(n) = doc.get_node(id) else { continue };
            let Some(el) = n.element_data() else { continue };
            if n.flags.contains(NodeFlags::IS_PARSER_INERT_SCRIPT)
                || el.has_attr(LocalName::from("nomodule"))
                || el.name.ns.as_ref() != "http://www.w3.org/1999/xhtml"
            {
                continue;
            }
            match el
                .attr(LocalName::from("type"))
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                ""
                | "application/javascript"
                | "text/javascript"
                | "text/ecmascript"
                | "application/ecmascript" => {}
                "module" | "importmap" => {
                    // Skip module/importmap scripts in classic V8 comparison mode
                    // rather than aborting execution of the remaining classic scripts.
                    continue;
                }
                _ => continue,
            }
            scripts.push(match el.attr(LocalName::from("src")) {
                Some(src) => Err(doc.url().join(src).map_err(|e| e.to_string())?),
                None => Ok(n.text_content()),
            });
        }
        let profile = std::env::var_os("CHUZZ_PROFILE").is_some();
        let total_start = Instant::now();
        let mut total_bytes: usize = 0;
        let mut total_exec = Duration::ZERO;
        let mut script_count: usize = 0;
        let mut first_error: Option<String> = None;
        for (idx, script) in scripts.into_iter().enumerate() {
            let (label, source) = match script {
                Ok(inline) => (format!("inline#{idx}"), inline),
                Err(url) => match fetch.fetch_for_document(&url, Some(doc.url())) {
                    Ok(source) => (url.to_string(), source),
                    Err(e) => {
                        if first_error.is_none() {
                            first_error = Some(e.to_string());
                        }
                        continue;
                    }
                },
            };
            script_count += 1;
            total_bytes += source.len();
            let t0 = Instant::now();
            let run_res = self.run(doc, &source, false);
            let elapsed = t0.elapsed();
            total_exec += elapsed;
            if profile && elapsed >= Duration::from_millis(1) {
                eprintln!(
                    "[chuzz-profile] v8 script {label} ({} bytes): {:.2} ms",
                    source.len(),
                    elapsed.as_secs_f64() * 1000.0
                );
            }
            if let Err(err) = run_res {
                eprintln!("v8 script error: {err}");
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
        }
        let _ = self.run(doc,"document.readyState='interactive';document.dispatchEvent(new Event('DOMContentLoaded'));document.readyState='complete';dispatchEvent(new Event('load'));",false);
        if profile {
            eprintln!(
                "[chuzz-profile] v8 total: scripts={script_count} bytes={total_bytes} exec_ms={:.2} wall_ms={:.2}",
                total_exec.as_secs_f64() * 1000.0,
                total_start.elapsed().as_secs_f64() * 1000.0
            );
        }
        let _ = first_error;
        Ok(())
    }
}

impl Realm {
    pub fn dispatch(
        &mut self,
        doc: &mut BaseDocument,
        target: NodeId,
        name: &str,
    ) -> Result<bool, String> {
        let source = format!(
            "__chuzzDispatch('{}',{})",
            target.as_u64(),
            Value::from(name)
        );
        self.run(doc, &source, true).map(|result| result == true)
    }
}

pub(super) struct Events<'a>(pub &'a mut Realm, pub &'a mut Option<String>);
impl blitz_dom::EventHandler for Events<'_> {
    fn handle_event(
        &mut self,
        _chain: &[NodeId],
        event: &mut blitz_traits::events::DomEvent,
        document: &mut dyn blitz_dom::Document,
        state: &mut blitz_traits::events::EventState,
    ) {
        match self
            .0
            .dispatch(&mut document.inner_mut(), event.target, event.name())
        {
            Ok(false) => state.prevent_default(),
            Err(e) => *self.1 = Some(e),
            Ok(true) => {}
        }
    }
}
