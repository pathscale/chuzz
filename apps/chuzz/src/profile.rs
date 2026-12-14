//! `CHUZZ_PROFILE=<path.json>`: one wall-clock trace of the whole stack in
//! Chrome trace event format, recorded by `ekojit::perf_trace`. This module is
//! the chuzz side: start it from the environment, and record load phases,
//! WebGPU work and page marks. Every call is a relaxed atomic load when the
//! variable is unset; builds without the `javascript` feature get no-ops.

#[allow(dead_code)]
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Load,
    Gpu,
    GpuCompile,
    Mark,
}

#[cfg(all(feature = "javascript", feature = "ekojit"))]
mod imp {
    use super::Kind;
    use ekojit::perf_trace::{self as trace, Cat};

    fn cat(kind: Kind) -> Cat {
        match kind {
            Kind::Load => Cat::Load,
            Kind::Gpu => Cat::Gpu,
            Kind::GpuCompile => Cat::GpuCompile,
            Kind::Mark => Cat::Mark,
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

    pub(crate) fn set_origin(origin: std::time::Instant) {
        if trace::enabled() {
            trace::set_origin(origin);
        }
    }

    pub(crate) fn span(kind: Kind, name: &str, start: u64, a: u64, b: u64) {
        if trace::enabled() {
            trace::span(cat(kind), trace::intern(name), start, trace::now(), a, b);
        }
    }

    /// A span with explicit ends, in milliseconds on the page clock.
    pub(crate) fn span_ms(kind: Kind, name: &str, start_ms: f64, end_ms: f64) {
        if trace::enabled() {
            let ns = |ms: f64| (ms.max(0.0) * 1e6) as u64;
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
    pub(crate) fn set_origin(_origin: std::time::Instant) {}
    pub(crate) fn span(_kind: Kind, _name: &str, _start: u64, _a: u64, _b: u64) {}
    pub(crate) fn span_ms(_kind: Kind, _name: &str, _start_ms: f64, _end_ms: f64) {}
    pub(crate) fn instant(_kind: Kind, _name: &str) {}
}

pub use imp::start_from_env;
pub(crate) use imp::*;
