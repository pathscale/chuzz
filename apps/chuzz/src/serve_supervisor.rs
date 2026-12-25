//! The page and its local control socket share one process and nagoya tasks.

use std::cell::RefCell;
use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::{
    ffi::OsStrExt,
    fs::{OpenOptionsExt, PermissionsExt},
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Waker};
use std::time::{Duration, Instant};

use crate::serve::ControlBridgeRequest;
use blitz_control_protocol::latest::{Flag, Latest};
use blitz_control_protocol::{
    self as protocol, AgentAction, AgentControlRequest, DebugDescriptor, DebugEvent, DebugResponse,
    DebugStream, DiagnosticsRequest, IncomingRequest, NagoyaStream, framed_json_neutral,
};
use blitz_traits::net::Url;
use endpoint_libs::libs::ws::WireMessage;
use endpoint_libs::libs::ws::mcp_wire::{INVALID_REQUEST, JsonRpcError, JsonRpcId};
use endpoint_libs::libs::ws::transport::FramedError;
use futures::future::{Either, select};
use futures::{SinkExt, StreamExt};
use nagoya::net::{TcpListener, TcpStream};
use nagoya::reactor::{Addr, Reactor};

use super::page_control;

const LOOKUP_CLICK_TOOL: &str = "chuzz.lookup.click";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LookupClick {
    node_id: u64,
}

fn is_lookup_click_request(value: &serde_json::Value) -> bool {
    value.get("jsonrpc").and_then(serde_json::Value::as_str) == Some("2.0")
        && value.get("method").and_then(serde_json::Value::as_str) == Some("tools/call")
        && value
            .pointer("/params/name")
            .and_then(serde_json::Value::as_str)
            == Some(LOOKUP_CLICK_TOOL)
}

fn tools_list(
    id: JsonRpcId,
    lookup_bridge: bool,
) -> Result<WireMessage, protocol::DebugProtocolError> {
    let frame = protocol::encode_tools_list_response(id, true)?;
    if !lookup_bridge {
        return Ok(frame);
    }
    let mut value = protocol::decode_wire_value(frame)?;
    let tools = value
        .pointer_mut("/result/tools")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or(protocol::DebugProtocolError::UnexpectedMessage)?;
    tools.push(serde_json::json!({
        "name": LOOKUP_CLICK_TOOL,
        "description": "Click a live control with one scoped native GET form submission",
        "inputSchema": {
            "type": "object",
            "properties": { "node_id": { "type": "integer", "minimum": 0 } },
            "required": ["node_id"],
            "additionalProperties": false
        }
    }));
    Ok(WireMessage::text(serde_json::to_string(&value)?))
}

struct ControlState {
    sender: Mutex<page_control::Sender>,
    lookup_bridge: bool,
    events: Arc<Latest<DebugEvent>>,
    descriptor: PathBuf,
    ready: OnceLock<Url>,
    listener: Mutex<Option<TcpListener>>,
    gate: nagoya::sync::Semaphore,
}

static CONTROL: OnceLock<Arc<ControlState>> = OnceLock::new();
static WAKER: OnceLock<Waker> = OnceLock::new();

pub(super) fn events() -> Arc<Latest<DebugEvent>> {
    Arc::clone(&CONTROL.get().expect("control socket initialized").events)
}

pub(super) fn task_context() -> Context<'static> {
    Context::from_waker(WAKER.get().expect("document wake initialized"))
}

pub(super) fn network_wake() -> Waker {
    WAKER.get().expect("document wake initialized").clone()
}

pub(super) fn ready(url: &Url) {
    let state = CONTROL.get().expect("control socket initialized");
    if state.ready.set(url.clone()).is_ok() {
        println!("{}", state.descriptor.display());
        if std::io::stdout().flush().is_err() {
            std::process::exit(1);
        }
    }
}

#[cfg(not(unix))]
pub(super) fn start_worker(_: page_control::Sender, _: bool) -> Result<(), String> {
    Err("control requires an owner-only Unix socket".into())
}

#[cfg(unix)]
pub(super) fn start_worker(
    sender: page_control::Sender,
    lookup_bridge: bool,
) -> Result<(), String> {
    crate::sandbox::ensure()?;
    let _runtime = nagoya::runtime::background();
    static REACTOR: OnceLock<Result<Reactor, String>> = OnceLock::new();
    let reactor = REACTOR
        .get_or_init(|| Reactor::start().map_err(|error| error.to_string()))
        .as_ref()
        .map_err(Clone::clone)?;
    let dirs = crate::sandbox::directories().ok_or("sandbox directories unavailable")?;
    let directory = dirs.cache.join("control");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
        .map_err(|error| error.to_string())?;
    // Short: the socket lives under the cache directory and a Unix socket
    // path is limited to 104 bytes on macOS.
    let instance = format!(
        "{:x}{:04x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .subsec_nanos()
            & 0xffff
    );
    let descriptor = directory.join(format!("{instance}.json"));
    #[cfg(unix)]
    let (listener, published_address) = {
        let socket = descriptor.with_extension("sock");
        let address = Addr::path(socket.as_os_str().as_bytes())
            .map_err(|error| format!("control address: {error:?}"))?;
        let listener =
            TcpListener::bind(address, &reactor.handle()).map_err(|error| error.to_string())?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
        (listener, format!("unix://{}", socket.display()))
    };
    let published = DebugDescriptor {
        protocol_version: protocol::DEBUG_PROTOCOL_VERSION,
        pid: std::process::id(),
        instance_id: instance.clone(),
        address: published_address,
        renderer: "blitz".to_owned(),
        renderer_revision: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let bytes = serde_json::to_vec(&published).map_err(|error| error.to_string())?;
    let temp = directory.join(format!(".{instance}.json.tmp"));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&temp).map_err(|error| error.to_string())?;
    if let Err(error) = file.write_all(&bytes) {
        drop(file);
        let _ = fs::remove_file(&temp);
        return Err(error.to_string());
    }
    drop(file);
    if let Err(error) = fs::rename(&temp, &descriptor) {
        let _ = fs::remove_file(&temp);
        return Err(error.to_string());
    }
    WAKER
        .set(sender.document_waker())
        .map_err(|_| "document wake initialized twice")?;
    let state = Arc::new(ControlState {
        sender: Mutex::new(sender),
        lookup_bridge,
        events: Latest::new(),
        descriptor,
        ready: OnceLock::new(),
        listener: Mutex::new(Some(listener)),
        gate: nagoya::sync::Semaphore::new(16),
    });
    CONTROL
        .set(Arc::clone(&state))
        .map_err(|_| "control socket initialized twice")?;
    drop(nagoya::spawn(listen(state)));
    Ok(())
}

async fn listen(state: Arc<ControlState>) -> Arc<ControlState> {
    let listener = state
        .listener
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take()
        .expect("one listener task");
    while let Ok((stream, _)) = listener.accept().await {
        let work = Arc::new(ConnectionWork {
            state: Arc::clone(&state),
            stream: Mutex::new(Some(stream)),
        });
        drop(nagoya::spawn(crate::profile::polling(
            "rust.control.socket_poll",
            connection(work),
        )));
    }
    eprintln!("chuzz: control-listener-closed");
    std::process::exit(1);
}

struct ConnectionWork {
    state: Arc<ControlState>,
    stream: Mutex<Option<TcpStream>>,
}

enum Input {
    Message(Option<Result<WireMessage, FramedError>>),
    Event(Option<Box<DebugEvent>>, u64),
}

fn selected(streams: &[DebugStream], event: &DebugEvent) -> bool {
    match event {
        DebugEvent::DiagnosticLoss { stream, .. } => streams.contains(stream),
        DebugEvent::Snapshot(_) => streams.contains(&DebugStream::Snapshots),
        DebugEvent::Metrics(_) => streams.contains(&DebugStream::Metrics),
        DebugEvent::Console(_) => streams.contains(&DebugStream::Console),
        DebugEvent::RuntimeError(_) => streams.contains(&DebugStream::RuntimeErrors),
        DebugEvent::PaintCommitted { .. } => streams.contains(&DebugStream::Paint),
        _ => false,
    }
}

async fn response(state: &ControlState, request: ControlBridgeRequest) -> DebugResponse {
    scoped_response(state, request, false).await
}

async fn scoped_response(
    state: &ControlState,
    request: ControlBridgeRequest,
    lookup_click: bool,
) -> DebugResponse {
    let answer = page_control::Reply::new();
    let sent = state
        .sender
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .try_send(Arc::new((request, Arc::clone(&answer), lookup_click)));
    if sent.is_err() {
        return DebugResponse::Error(protocol::DebugError {
            code: "documentBusy".into(),
            message: "document request queue unavailable".into(),
        });
    }
    match nagoya::timeout(Duration::from_secs(60), answer.recv()).await {
        Ok(Some(response)) => {
            Arc::try_unwrap(response).unwrap_or_else(|response| response.as_ref().clone())
        }
        _ => DebugResponse::Error(protocol::DebugError {
            code: "pageUnresponsive".into(),
            message:
                "the page exceeded its response deadline; do not automatically retry an action"
                    .into(),
        }),
    }
}

async fn connection(work: Arc<ConnectionWork>) -> Arc<ConnectionWork> {
    let _lease = work.state.gate.acquire().await;
    let socket = work
        .stream
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take()
        .expect("one connection task");
    let mut wire = framed_json_neutral(NagoyaStream::new(socket));
    let mut observed = Vec::new();
    let mut seen = work.state.events.revision();
    loop {
        let input = if observed.is_empty() {
            Input::Message(wire.next().await)
        } else {
            let message = wire.next();
            let changed = work.state.events.changed_since(seen);
            futures::pin_mut!(message, changed);
            match select(message, changed).await {
                Either::Left((message, _)) => Input::Message(message),
                Either::Right(((event, revision), _)) => {
                    Input::Event(event.map(Box::new), revision)
                }
            }
        };
        let message = match input {
            Input::Event(event, revision) => {
                seen = revision;
                if let Some(event) = event
                    && selected(&observed, &event)
                    && let Ok(frame) = protocol::encode_diagnostics_event(&event)
                    && wire.send(frame).await.is_err()
                {
                    break;
                }
                continue;
            }
            Input::Message(Some(Ok(message))) => message,
            Input::Message(_) => break,
        };
        let frame = match protocol::decode_wire_value(message) {
            Ok(value) if is_lookup_click_request(&value) => {
                let id = protocol::peek_value_request_id(&value);
                let args = value
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_default();
                match (work.state.lookup_bridge, id, serde_json::from_value(args)) {
                    (true, Some(id), Ok(LookupClick { node_id })) => {
                        let request = ControlBridgeRequest::Agent(AgentControlRequest::Act(
                            AgentAction::Click { node_id },
                        ));
                        protocol::encode_response(
                            id,
                            &scoped_response(&work.state, request, true).await,
                        )
                    }
                    (_, id, _) => protocol::encode_rpc_error(
                        id,
                        JsonRpcError::new(INVALID_REQUEST, "invalid lookup click"),
                    ),
                }
            }
            Ok(value) => {
                let id = protocol::peek_value_request_id(&value);
                match protocol::decode_incoming_value(value) {
                    Ok(IncomingRequest::Initialize { id }) => protocol::encode_initialize_response(
                        id,
                        "chuzz-headless",
                        env!("CARGO_PKG_VERSION"),
                    ),
                    Ok(IncomingRequest::Initialized) => continue,
                    Ok(IncomingRequest::ToolsList { id }) => {
                        tools_list(id, work.state.lookup_bridge)
                    }
                    Ok(IncomingRequest::Agent { id, request }) => protocol::encode_response(
                        id,
                        &response(&work.state, ControlBridgeRequest::Agent(request)).await,
                    ),
                    Ok(IncomingRequest::Diagnostics {
                        id,
                        request: DiagnosticsRequest::Observe { streams },
                    }) => {
                        observed = streams;
                        seen = work.state.events.revision();
                        protocol::encode_response(id, &DebugResponse::Ack)
                    }
                    Ok(IncomingRequest::Diagnostics { id, request }) => protocol::encode_response(
                        id,
                        &response(&work.state, ControlBridgeRequest::Diagnostics(request)).await,
                    ),
                    Ok(IncomingRequest::Targeted { id, request }) => {
                        let streams = match &request.command {
                            protocol::TargetCommand::Diagnostics(DiagnosticsRequest::Observe {
                                streams,
                            }) => Some(streams.clone()),
                            _ => None,
                        };
                        let after = request.options.after_sequence;
                        let result =
                            if after.is_some_and(|after| after > work.state.events.revision()) {
                                DebugResponse::Error(protocol::target::error(
                                    "invalidSequence",
                                    "afterSequence exceeds the current revision",
                                ))
                            } else {
                                response(&work.state, ControlBridgeRequest::Targeted(request)).await
                            };
                        if matches!(result.unscoped(), DebugResponse::Ack)
                            && let Some(streams) = streams
                        {
                            observed = streams;
                            seen = after.unwrap_or_else(|| work.state.events.revision());
                        }
                        protocol::encode_response(id, &result)
                    }
                    Ok(_) => protocol::encode_rpc_error(
                        id,
                        JsonRpcError::new(INVALID_REQUEST, "unsupported control request"),
                    ),
                    Err(error) => protocol::encode_rpc_error(
                        id,
                        JsonRpcError::new(INVALID_REQUEST, error.to_string()),
                    ),
                }
            }
            Err(error) => protocol::encode_rpc_error(
                None,
                JsonRpcError::new(INVALID_REQUEST, error.to_string()),
            ),
        };
        let Ok(frame) = frame else {
            break;
        };
        if wire.send(frame).await.is_err() {
            break;
        }
    }
    drop(_lease);
    work
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Operation {
    Load,
    Poll(&'static str, u64),
    Resolve,
    Action,
    Storage,
    Request,
}

struct Deadline {
    done: Arc<Flag>,
    operation: Operation,
    duration: Duration,
    poll_trace: Option<PollTrace>,
}

struct PollTrace {
    start: Instant,
    phase: Mutex<&'static str>,
}

thread_local! {
    static ACTIVE_POLL: RefCell<Option<Arc<Deadline>>> = const { RefCell::new(None) };
}

// Keep the active phase available to the watchdog.
pub(crate) fn poll_phase<T>(phase: &'static str, run: impl FnOnce() -> T) -> T {
    struct Restore<'a>(&'a Mutex<&'static str>, &'static str);

    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            if let Ok(mut phase) = self.0.lock() {
                *phase = self.1;
            }
        }
    }

    let active = ACTIVE_POLL.with_borrow(Clone::clone);
    let _restore = active
        .as_ref()
        .and_then(|work| work.poll_trace.as_ref())
        .and_then(|trace| {
            let previous = std::mem::replace(&mut *trace.phase.lock().ok()?, phase);
            Some(Restore(&trace.phase, previous))
        });
    let fetch = match active.as_ref().map(|work| work.operation) {
        Some(Operation::Poll(_, id)) if phase == "script.fetch" => {
            Some((id, std::thread::current().id(), Instant::now()))
        }
        _ => None,
    };
    if let Some((id, thread, _)) = fetch {
        eprintln!("chuzz: script-fetch poll={id} thread={thread:?} phase=begin");
    }
    let result = run();
    if let Some((id, thread, start)) = fetch {
        eprintln!(
            "chuzz: script-fetch poll={id} thread={thread:?} phase=returned elapsed_ms={}",
            start.elapsed().as_millis(),
        );
    }
    result
}

pub(super) struct OperationGuard {
    work: Arc<Deadline>,
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        self.work.done.raise();
        if self.work.poll_trace.is_some() {
            ACTIVE_POLL.with_borrow_mut(|active| *active = None);
        }
    }
}

fn cached_activation_secs() -> Option<u64> {
    static VALUE: OnceLock<Option<u64>> = OnceLock::new();
    *VALUE.get_or_init(|| {
        std::env::var("CHUZZ_ACTIVATION_SECS")
            .ok()
            .and_then(|secs| secs.parse::<u64>().ok())
    })
}

fn cached_request_secs() -> Option<u64> {
    static VALUE: OnceLock<Option<u64>> = OnceLock::new();
    *VALUE.get_or_init(|| {
        std::env::var("CHUZZ_REQUEST_SECS")
            .ok()
            .and_then(|secs| secs.parse::<u64>().ok())
    })
}

pub(super) fn operation(operation: Operation) -> OperationGuard {
    let duration = match operation {
        Operation::Load => cached_activation_secs().map_or(Duration::from_secs(60), |secs| {
            Duration::from_secs(secs.max(60) * 2)
        }),
        // Process-kill backstop only: it must never fire before the engine's own script budget
        // (60 s, or CHUZZ_ACTIVATION_SECS, which terminates guest script gracefully). So it is
        // twice that budget: 120 s by default, like a load.
        Operation::Poll(..) | Operation::Resolve | Operation::Action => cached_activation_secs()
            .map_or(Duration::from_secs(120), |secs| {
                Duration::from_secs(secs.max(60) * 2)
            }),
        Operation::Storage => Duration::from_secs(2),
        // Diagnostics/agent requests run inside the page's script lane; a page
        // that is busy or blocked inside a synchronous shim call keeps the
        // request waiting. Allow an explicit override while debugging an
        // interaction instead of killing the process at ten seconds.
        Operation::Request => {
            cached_request_secs().map_or(Duration::from_secs(10), Duration::from_secs)
        }
    };
    let poll_trace = match operation {
        Operation::Poll(_, id) if id != 0 => Some(PollTrace {
            start: Instant::now(),
            phase: Mutex::new("runtime"),
        }),
        _ => None,
    };
    let work = Arc::new(Deadline {
        done: Flag::new(),
        operation,
        duration,
        poll_trace,
    });
    if work.poll_trace.is_some() {
        ACTIVE_POLL.with_borrow_mut(|active| *active = Some(Arc::clone(&work)));
    }
    drop(nagoya::spawn(deadline(Arc::clone(&work))));
    OperationGuard { work }
}

async fn deadline(work: Arc<Deadline>) -> Arc<Deadline> {
    let arm_delay = work.poll_trace.as_ref().map(|trace| trace.start.elapsed());
    let started = Instant::now();
    if nagoya::timeout(work.duration, work.done.raised())
        .await
        .is_err()
    {
        if let Operation::Poll(site, id) = work.operation {
            if let (Some(trace), Some(arm_delay)) = (&work.poll_trace, arm_delay) {
                let phase = trace.phase.try_lock().map_or("transition", |phase| *phase);
                eprintln!(
                    "chuzz: page-execution-deadline: Poll site={site} id={id} phase={phase} elapsed_ms={} watchdog_arm_ms={} budget_ms={}",
                    trace.start.elapsed().as_millis(),
                    arm_delay.as_millis(),
                    work.duration.as_millis(),
                );
            } else {
                eprintln!(
                    "chuzz: page-execution-deadline: Poll site={site} id={id} elapsed_ms={} budget_ms={}",
                    started.elapsed().as_millis(),
                    work.duration.as_millis(),
                );
            }
        } else {
            eprintln!("chuzz: page-execution-deadline: {:?}", work.operation);
        }
        std::process::exit(124);
    }
    work
}
