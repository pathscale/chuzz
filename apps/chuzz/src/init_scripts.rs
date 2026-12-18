//! Scripts an agent registers through diagnostics (`addInitScript`) to run in every
//! document loaded afterwards, before the document's own scripts.

use std::sync::{Arc, Mutex};

static SCRIPTS: Mutex<Vec<Arc<str>>> = Mutex::new(Vec::new());

pub fn add(script: &str) {
    SCRIPTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(Arc::from(script));
}

pub fn clear() {
    SCRIPTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
}

/// The registered scripts, in the order they were added.
pub fn snapshot() -> Vec<Arc<str>> {
    SCRIPTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Answer the init-script requests; `None` for every other request.
pub fn handle(
    request: &blitz_control_protocol::DiagnosticsRequest,
) -> Option<blitz_control_protocol::DebugResponse> {
    use blitz_control_protocol::{DebugResponse, DiagnosticsRequest};
    match request {
        DiagnosticsRequest::AddInitScript { script } => {
            add(script);
            Some(DebugResponse::Ack)
        }
        DiagnosticsRequest::ClearInitScripts => {
            clear();
            Some(DebugResponse::Ack)
        }
        _ => None,
    }
}
