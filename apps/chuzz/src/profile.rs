//! `CHUZZ_PROFILE=<path.json>`: one wall-clock trace of the whole stack in
//! Chrome trace event format, recorded by `ekojit::perf_trace`. This module is
//! the chuzz side: start it from the environment, and record Rust phases,
//! WebGPU work and page marks. Every call is a relaxed atomic load when the
//! variable is unset; builds without the `javascript` feature get no-ops.

#[allow(dead_code)]
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Load,
    Gpu,
    GpuCompile,
    Mark,
    Frame,
    Layout,
}

#[cfg(all(feature = "javascript", feature = "ekojit"))]
mod imp {
    use super::Kind;
    use std::future::Future;

    use ekojit::perf_trace::{self as trace, Cat};

    fn cat(kind: Kind) -> Cat {
        match kind {
            Kind::Load => Cat::Load,
            Kind::Gpu => Cat::Gpu,
            Kind::GpuCompile => Cat::GpuCompile,
            Kind::Mark => Cat::Mark,
            Kind::Frame => Cat::Frame,
            Kind::Layout => Cat::Layout,
        }
    }

    pub fn start_from_env() {
        let Some(path) = std::env::var_os("CHUZZ_PROFILE") else {
            return;
        };
        if let Err(error) = trace::start(std::path::Path::new(&path)) {
            eprintln!("chuzz: CHUZZ_PROFILE {}: {error}", path.to_string_lossy());
        }
    }

    #[inline]
    pub(crate) fn enabled() -> bool {
        trace::enabled()
    }

    #[inline]
    pub(crate) fn now() -> u64 {
        trace::now()
    }

    #[inline]
    pub(crate) fn scope(kind: Kind, name: &'static str) -> Option<trace::Span> {
        trace::Span::begin(cat(kind), name)
    }

    /// Record active polls on the thread that really drives them.
    pub(crate) async fn polling<F: Future>(name: &'static str, future: F) -> F::Output {
        if !trace::enabled() {
            return future.await;
        }
        let mut future = std::pin::pin!(future);
        std::future::poll_fn(|cx| {
            let _poll = scope(Kind::Frame, name);
            future.as_mut().poll(cx)
        })
        .await
    }

    /// The caller is blocked between polls. Active polls are nested inside
    /// the wait so its exclusive time can be attributed to waiting.
    #[inline]
    pub(crate) fn block_on<F: Future>(name: &'static str, future: F) -> F::Output {
        if !trace::enabled() {
            return nagoya::block_on(future);
        }
        let _wait = trace::Span::begin(Cat::Idle, name);
        nagoya::block_on(polling("rust.block_on.poll", future))
    }

    pub(crate) fn span(kind: Kind, name: &str, start: u64, a: u64, b: u64) {
        if trace::enabled() {
            trace::span(cat(kind), trace::intern(name), start, trace::now(), a, b);
        }
    }

    /// A span with explicit ends, in milliseconds on the page clock.
    pub(crate) fn span_ms(
        kind: Kind,
        name: &str,
        origin: std::time::Instant,
        start_ms: f64,
        end_ms: f64,
    ) {
        if trace::enabled() {
            let offset = trace::stamp(origin);
            let ns = |ms: f64| offset.saturating_add((ms.max(0.0) * 1e6) as u64);
            trace::span(
                cat(kind),
                trace::intern(name),
                ns(start_ms),
                ns(end_ms),
                0,
                0,
            );
        }
    }

    pub(crate) fn instant(kind: Kind, name: &str) {
        if trace::enabled() {
            trace::instant(cat(kind), trace::intern(name), trace::now());
        }
    }
}

#[cfg(not(all(feature = "javascript", feature = "ekojit")))]
#[allow(dead_code)]
mod imp {
    use super::Kind;
    pub fn start_from_env() {}
    pub(crate) fn enabled() -> bool {
        false
    }
    pub(crate) fn now() -> u64 {
        0
    }
    pub(crate) fn span(_kind: Kind, _name: &str, _start: u64, _a: u64, _b: u64) {}
    pub(crate) fn instant(_kind: Kind, _name: &str) {}
    pub(crate) struct InactiveSpan;
    impl Drop for InactiveSpan {
        fn drop(&mut self) {}
    }
    pub(crate) fn scope(_kind: Kind, _name: &'static str) -> Option<InactiveSpan> {
        None
    }
    pub(crate) async fn polling<F: std::future::Future>(
        _name: &'static str,
        future: F,
    ) -> F::Output {
        future.await
    }
    pub(crate) fn block_on<F: std::future::Future>(_name: &'static str, future: F) -> F::Output {
        nagoya::block_on(future)
    }
}

pub use imp::start_from_env;
pub(crate) use imp::*;
