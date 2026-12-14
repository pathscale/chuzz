//! The local control socket, ported from AgencyZero's `agent_control_server`.
//!
//! A Unix socket at a `0600` path with a `0600` JSON descriptor beside it
//! carrying the pid, address and protocol version, so a client can find a
//! running browser without being told where to look. Clients speak MCP
//! JSON-RPC over endpoint-libs framed text.
//!
//! Requests arrive on reactor sockets and are answered where the document
//! lives. The bridge preserves its published request and reply types.

use std::fs::{OpenOptions, remove_file};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use blitz_control_protocol::latest::{Flag, Once};
use blitz_control_protocol::{NagoyaStream, framed_json_neutral};
use endpoint_libs::libs::ws::WireMessage;
use nagoya::reactor::socket::TcpListener as BoundListener;
use nagoya::reactor::{Addr, Reactor, TcpListener, TcpStream};
use serde::{Deserialize, Serialize};

use crate::{AgentControlRequest, CONTROL_PROTOCOL_VERSION, ControlError, ControlResponse};

/// Published beside the socket so a client can discover a running browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlDescriptor {
    pub protocol_version: u32,
    pub pid: u32,
    pub address: String,
    pub renderer: String,
}

/// Runs a request on the UI thread and resolves when it has been answered.
pub type ControlBridge =
    Arc<dyn Fn(AgentControlRequest) -> Arc<Once<ControlResponse>> + Send + Sync + 'static>;

/// Control work and its finished answer remain typed Arc pointers.
pub type ArcControlBridge = Arc<
    dyn Fn(Arc<AgentControlRequest>) -> Arc<Once<Arc<ControlResponse>>> + Send + Sync + 'static,
>;

struct BridgeReply {
    legacy: Arc<Once<ControlResponse>>,
    finished: Arc<Once<Arc<ControlResponse>>>,
}

fn enqueue_reply(work: Arc<BridgeReply>) -> nagoya::JoinHandle<Arc<BridgeReply>> {
    nagoya::spawn(async move {
        let response = work.legacy.recv().await.unwrap_or_else(|| {
            ControlResponse::Error(ControlError::new(
                "bridge_closed",
                "the UI-thread control bridge closed",
            ))
        });
        work.finished.fill(Arc::new(response));
        work
    })
}

pub struct ControlServer {
    descriptor_path: PathBuf,
    socket_path: PathBuf,
    address: String,
    shutdown: Option<Arc<Flag>>,
    task: Option<nagoya::JoinHandle<Arc<()>>>,
    _reactor: Arc<Reactor>,
}

impl ControlServer {
    /// Bind the socket and publish the descriptor. Reactor readiness drives
    /// the listener independently of the UI.
    pub fn start(bridge: ControlBridge) -> io::Result<Self> {
        let typed: ArcControlBridge = Arc::new(move |request| {
            let request = Arc::try_unwrap(request)
                .unwrap_or_else(|_| panic!("legacy bridge request ownership was retained"));
            let legacy = bridge(request);
            let finished = Once::new();
            drop(enqueue_reply(Arc::new(BridgeReply {
                legacy,
                finished: Arc::clone(&finished),
            })));
            finished
        });
        Self::start_arc(typed)
    }

    /// Bind the same local protocol with typed Arc request/reply ownership.
    pub fn start_arc(bridge: ArcControlBridge) -> io::Result<Self> {
        let descriptor_path = runtime_dir().join(format!("chuzz-{}.json", std::process::id()));
        let socket_path = descriptor_path.with_extension("sock");
        if let Some(parent) = descriptor_path.parent() {
            std::fs::create_dir_all(parent)?;
            // The directory carries the access control, set before anything
            // inside it exists. A socket is created by bind already listening,
            // so a mode applied to it afterwards is always late.
            #[cfg(unix)]
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            // Sweep other dead instances before publishing this one.
            let _ = sweep_stale_controls(parent);
        }

        #[cfg(unix)]
        let (listener, address) = {
            // A stale socket from a killed process would refuse the bind.
            let _ = remove_file(&socket_path);
            let addr = Addr::path(socket_path.as_os_str().as_bytes())
                .map_err(|_| std::io::Error::other("socket path is not a valid unix address"))?;
            let listener = BoundListener::bind(addr, 128)
                .map_err(|error| std::io::Error::other(format!("bind: {error:?}")))?;
            std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;
            let address = format!("unix://{}", socket_path.display());
            (listener, address)
        };

        #[cfg(not(unix))]
        let (listener, address) = {
            let listener = BoundListener::bind(Addr::localhost(0), 128)
                .map_err(|error| std::io::Error::other(format!("bind: {error:?}")))?;
            let port = listener
                .local_addr()
                .map_err(|error| std::io::Error::other(format!("local_addr: {error:?}")))?
                .port();
            let address = format!("tcp://127.0.0.1:{port}");
            (listener, address)
        };

        let reactor = Arc::new(
            Reactor::start().map_err(|error| io::Error::other(format!("reactor: {error:?}")))?,
        );
        let listener = TcpListener::from_listener(listener, &reactor.handle())
            .map_err(|error| io::Error::other(format!("register listener: {error:?}")))?;

        write_descriptor(
            &descriptor_path,
            &ControlDescriptor {
                protocol_version: CONTROL_PROTOCOL_VERSION,
                pid: std::process::id(),
                address: address.clone(),
                renderer: "blitz".to_owned(),
            },
        )?;

        let shutdown_tx = Flag::new();
        let shutdown_rx = Arc::clone(&shutdown_tx);
        let task_reactor = Arc::clone(&reactor);
        let task = nagoya::spawn(async move {
            let _reactor = task_reactor;
            run(listener, bridge, shutdown_rx).await;
            Arc::new(())
        });

        Ok(Self {
            descriptor_path,
            socket_path,
            address,
            shutdown: Some(shutdown_tx),
            task: Some(task),
            _reactor: reactor,
        })
    }

    pub fn socket_path(&self) -> &std::path::Path {
        &self.socket_path
    }

    pub fn descriptor_path(&self) -> &std::path::Path {
        &self.descriptor_path
    }

    pub fn address(&self) -> &str {
        &self.address
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            shutdown.raise();
        }
        if let Some(task) = self.task.take() {
            task.cancel();
        }
        // Leaving either behind would advertise a browser that is gone.
        #[cfg(unix)]
        let _ = remove_file(&self.socket_path);
        let _ = remove_file(&self.descriptor_path);
    }
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("CHUZZ_CONTROL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

#[cfg(unix)]
fn sweep_stale_controls(directory: &Path) -> io::Result<()> {
    // SAFETY: geteuid takes no arguments and has no memory preconditions.
    let uid = unsafe { libc::geteuid() };
    for entry in std::fs::read_dir(directory)? {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(digits) = name
            .strip_prefix("chuzz-")
            .and_then(|name| name.strip_suffix(".json"))
        else {
            continue;
        };
        let Ok(pid) = digits.parse::<libc::pid_t>() else {
            continue;
        };
        if pid <= 0 || name != format!("chuzz-{pid}.json") {
            continue;
        }

        let descriptor_path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&descriptor_path) else {
            continue;
        };
        if metadata.uid() != uid || !metadata.is_file() || metadata.len() > 65_536 {
            continue;
        }
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&descriptor_path)
        else {
            continue;
        };
        let Ok(opened) = file.metadata() else {
            continue;
        };
        if opened.uid() != uid
            || !opened.is_file()
            || opened.dev() != metadata.dev()
            || opened.ino() != metadata.ino()
            || opened.len() > 65_536
        {
            continue;
        }
        let Ok(descriptor) = serde_json::from_reader::<_, ControlDescriptor>(file.take(65_537))
        else {
            continue;
        };
        let socket_path = descriptor_path.with_extension("sock");
        if descriptor.pid != pid as u32
            || descriptor.address != format!("unix://{}", socket_path.display())
        {
            continue;
        }

        // SAFETY: pid is positive and representable; signal 0 only probes existence.
        if unsafe { libc::kill(pid, 0) } >= 0
            || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        {
            continue;
        }

        match std::fs::symlink_metadata(&socket_path) {
            Ok(socket) => {
                if socket.uid() != uid
                    || !socket.file_type().is_socket()
                    || !remove_unchanged_control(&socket_path, &socket)
                {
                    continue;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => continue,
        }
        let _ = remove_unchanged_control(&descriptor_path, &opened);
    }
    Ok(())
}

#[cfg(unix)]
fn remove_unchanged_control(path: &Path, expected: &std::fs::Metadata) -> bool {
    let Ok(current) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if current.uid() != expected.uid()
        || current.dev() != expected.dev()
        || current.ino() != expected.ino()
        || current.mode() != expected.mode()
    {
        return false;
    }
    remove_file(path).is_ok()
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    const ERROR_ACCESS_DENIED: i32 = 5;
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit_handles: i32, process_id: u32) -> isize;
        fn GetExitCodeProcess(process: isize, exit_code: *mut u32) -> i32;
        fn CloseHandle(object: isize) -> i32;
    }
    // SAFETY: OpenProcess returns 0 on failure; non-zero handles are closed before return.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle == 0 {
        return io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED);
    }
    let mut exit_code = 0u32;
    let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
    unsafe { CloseHandle(handle) };
    ok != 0 && exit_code == STILL_ACTIVE
}

#[cfg(not(unix))]
fn sweep_stale_controls(directory: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(directory)? {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(digits) = name
            .strip_prefix("chuzz-")
            .and_then(|name| name.strip_suffix(".json"))
        else {
            continue;
        };
        let Ok(pid) = digits.parse::<u32>() else {
            continue;
        };
        if pid == 0 || name != format!("chuzz-{pid}.json") {
            continue;
        }
        let descriptor_path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&descriptor_path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > 65_536 {
            continue;
        }
        let Ok(file) = OpenOptions::new().read(true).open(&descriptor_path) else {
            continue;
        };
        let Ok(descriptor) = serde_json::from_reader::<_, ControlDescriptor>(file.take(65_537))
        else {
            continue;
        };
        if descriptor.pid != pid {
            continue;
        }
        #[cfg(windows)]
        if process_alive(pid) {
            continue;
        }
        let _ = remove_file(&descriptor_path);
    }
    Ok(())
}

fn write_descriptor(path: &std::path::Path, descriptor: &ControlDescriptor) -> io::Result<()> {
    let encoded = serde_json::to_vec_pretty(descriptor)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut options = OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path)?;
    file.write_all(&encoded)
}
async fn run(listener: TcpListener, bridge: ArcControlBridge, shutdown: Arc<Flag>) {
    use futures::StreamExt;
    use futures::future::{Either, select};
    use futures::stream::FuturesUnordered;

    if cfg!(feature = "reactor-witness")
        && std::env::var("CHUZZ_REACTOR_DEFECT").as_deref() == Ok("control-listener")
    {
        shutdown.raised().await;
        return;
    }
    let mut connections = FuturesUnordered::new();
    loop {
        let stopping = shutdown.raised();
        let accepted = listener.accept();
        futures::pin_mut!(stopping, accepted);
        let accepted = if connections.is_empty() {
            match select(stopping, accepted).await {
                Either::Left(_) => break,
                Either::Right((accepted, _)) => accepted,
            }
        } else {
            let progress = select(accepted, connections.next());
            futures::pin_mut!(progress);
            match select(stopping, progress).await {
                Either::Left(_) => break,
                Either::Right((Either::Left((accepted, _)), _)) => accepted,
                Either::Right((Either::Right(_), _)) => continue,
            }
        };
        let Ok((stream, _)) = accepted else {
            break;
        };
        connections.push(handle_connection(stream, Arc::clone(&bridge)));
    }
}

async fn handle_connection(stream: TcpStream, bridge: ArcControlBridge) {
    use futures::{SinkExt, StreamExt};

    let mut stream = framed_json_neutral(NagoyaStream::new(stream));
    while let Some(message) = stream.next().await {
        let response = match message {
            Ok(WireMessage::Text(text)) => match serde_json::from_str::<AgentControlRequest>(&text)
            {
                Ok(request) => bridge(Arc::new(request)).recv().await.unwrap_or_else(|| {
                    Arc::new(ControlResponse::Error(ControlError::new(
                        "bridge_closed",
                        "the UI-thread control bridge closed",
                    )))
                }),
                Err(error) => Arc::new(ControlResponse::Error(ControlError::new(
                    "invalid_request",
                    error.to_string(),
                ))),
            },
            Ok(WireMessage::Close(_)) => break,
            Ok(_) => continue,
            Err(error) => Arc::new(ControlResponse::Error(ControlError::new(
                "transport",
                error.to_string(),
            ))),
        };

        let encoded = serde_json::to_string(response.as_ref()).unwrap_or_else(|error| {
            // The fallback is a literal so it cannot itself fail to encode.
            format!(
                r#"{{"result":"error","value":{{"code":"encode","message":"{}"}}}}"#,
                error.to_string().replace('"', "'")
            )
        });
        if stream
            .send(WireMessage::Text(encoded.into()))
            .await
            .is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use endpoint_libs::libs::ws::MessageStream;
    use endpoint_libs::libs::ws::transport::TransportStream;

    #[test]
    fn the_descriptor_round_trips() {
        let descriptor = ControlDescriptor {
            protocol_version: CONTROL_PROTOCOL_VERSION,
            pid: 4321,
            address: "unix:///tmp/chuzz-4321.sock".to_owned(),
            renderer: "blitz".to_owned(),
        };
        let encoded = serde_json::to_value(&descriptor).unwrap();
        assert_eq!(encoded["protocolVersion"], CONTROL_PROTOCOL_VERSION);
        assert_eq!(encoded["pid"], 4321);
        assert_eq!(
            serde_json::from_value::<ControlDescriptor>(encoded).unwrap(),
            descriptor
        );
    }

    #[test]
    fn a_client_gets_an_answer_and_teardown_removes_both_files() {
        nagoya::block_on(async {
            let dir =
                std::env::temp_dir().join(format!("chuzz-control-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            // SAFETY: single-threaded test, set before the server reads it.
            unsafe { std::env::set_var("CHUZZ_CONTROL_DIR", &dir) };

            let bridge: ControlBridge = Arc::new(|_request| {
                let answer = Once::new();
                answer.fill(ControlResponse::Ok);
                answer
            });
            let server = ControlServer::start(bridge).unwrap();
            let socket_path = server.socket_path().to_path_buf();
            let descriptor_path = server.descriptor_path().to_path_buf();

            #[cfg(unix)]
            assert!(socket_path.exists(), "socket was not bound");
            assert!(descriptor_path.exists(), "descriptor was not published");

            #[cfg(unix)]
            {
                let mode = std::fs::metadata(&descriptor_path)
                    .unwrap()
                    .permissions()
                    .mode();
                assert_eq!(mode & 0o777, 0o600, "descriptor must not be world readable");
            }

            let addr = if let Some(rest) = server.address().strip_prefix("tcp://") {
                let parsed: std::net::SocketAddr = rest.parse().unwrap();
                match parsed {
                    std::net::SocketAddr::V4(v4) => Addr::V4(v4.ip().octets(), v4.port()),
                    std::net::SocketAddr::V6(v6) => {
                        Addr::V6Scoped(v6.ip().octets(), v6.port(), v6.scope_id())
                    }
                }
            } else {
                #[cfg(unix)]
                {
                    Addr::path(socket_path.as_os_str().as_bytes()).unwrap()
                }
                #[cfg(not(unix))]
                panic!(
                    "unexpected non-tcp address on non-unix host: {}",
                    server.address()
                );
            };
            // Held for the whole test. As a temporary inside the `connect` call
            // it was dropped at the end of that statement, and dropping a
            // `Reactor` stops the thread that drives its sockets: the request
            // went out, the answer was never read, and the test hung for good.
            let client_reactor = Reactor::start().unwrap();
            let stream = TcpStream::connect(addr, &client_reactor.handle())
                .await
                .unwrap();
            let mut client = TransportStream::new(framed_json_neutral(NagoyaStream::new(stream)));
            let request = serde_json::to_string(&AgentControlRequest::Inspect {
                root: None,
                max_depth: 2,
                include_attrs: crate::AttrScope::None,
            })
            .unwrap();
            client
                .send(WireMessage::Text(request.into()))
                .await
                .unwrap();
            let WireMessage::Text(reply) = client.recv().await.unwrap().unwrap() else {
                panic!("expected a text reply");
            };
            assert_eq!(
                serde_json::from_str::<ControlResponse>(&reply).unwrap(),
                ControlResponse::Ok
            );

            drop(client);
            drop(server);
            assert!(!socket_path.exists(), "socket outlived the server");
            assert!(!descriptor_path.exists(), "descriptor outlived the server");
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
