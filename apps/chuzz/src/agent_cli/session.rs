use super::CliError;
use super::adapter::SiteAdapter;
use blitz_control_protocol::client::{Client, discover};
use blitz_control_protocol::{AgentControlRequest, DebugResponse, DiagnosticsRequest};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

const SESSION_FILE_NAME: &str = "agent-session.json";
const SESSION_TEMP_FILE_NAME: &str = "agent-session.json.tmp";
const HEADLESS_LOG_FILE_NAME: &str = "headless.stderr.log";
const SOCKET_SUFFIX_RESERVE: &str = "ffffffffffff.sock";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecord {
    pub site: String,
    pub pid: u32,
    pub descriptor_path: String,
    pub initial_url: String,
}

pub struct AttachedSession {
    pub client: Client,
    pub record: SessionRecord,
    pub reattached: bool,
}

pub fn resolve_profile_dir(site: &str, override_dir: Option<&Path>) -> Result<PathBuf, CliError> {
    validate_site_segment(site)?;
    let raw_target = match override_dir {
        Some(path) => expand_absolute(path)?,
        None => default_profile_root()?.join("agent").join(site),
    };

    ensure_private_profile_dir(&raw_target)?;
    let canonical = raw_target.canonicalize().map_err(|error| {
        CliError::runtime(format!(
            "resolving profile {}: {error}",
            raw_target.display()
        ))
    })?;
    verify_private_directory(&canonical)?;
    verify_socket_path_budget(&canonical)?;
    Ok(canonical)
}

fn validate_site_segment(site: &str) -> Result<(), CliError> {
    if site.is_empty()
        || !site
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(CliError::usage(format!(
            "invalid site name '{site}' (only ASCII letters, digits, '-' and '_' are allowed)"
        )));
    }
    Ok(())
}

fn expand_absolute(path: &Path) -> Result<PathBuf, CliError> {
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(CliError::usage(format!(
            "profile path {} must not contain '..' parent traversal",
            path.display()
        )));
    }
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        let cwd = std::env::current_dir()
            .map_err(|error| CliError::runtime(format!("reading current directory: {error}")))?;
        Ok(cwd.join(path))
    }
}

/// Match the profile root that sandboxed Chuzz binaries actually use.
///
/// On macOS `sandbox::install` places the active browser profile under
/// `~/Library/Caches/ai.chuzz.browser/profile` (migrating the older
/// `Application Support` directory there) and `serve_supervisor` binds the
/// control socket under `<CHUZZ_CACHE_DIR>/control/<instance>.sock`. Using that
/// root keeps the default agent profile aligned with the sandboxed browser root
/// and well under macOS's 104-byte `sockaddr_un.sun_path` limit.
fn default_profile_root() -> Result<PathBuf, CliError> {
    if let Some(explicit) = std::env::var_os("CHUZZ_PROFILE_DIR") {
        return expand_absolute(&PathBuf::from(explicit));
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| CliError::runtime("HOME is not set; pass --profile <DIR>"))?;
        Ok(home.join("Library/Caches/ai.chuzz.browser/profile"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(chuzz::cookie_store::profile_directory())
    }
}

fn ensure_private_profile_dir(target: &Path) -> Result<(), CliError> {
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        fs::create_dir_all(parent).map_err(|error| {
            CliError::runtime(format!(
                "creating profile parent directory {}: {error}",
                parent.display()
            ))
        })?;
    }

    if let Ok(meta) = fs::symlink_metadata(target) {
        if meta.file_type().is_symlink() {
            return Err(CliError::runtime(format!(
                "refusing symlinked profile directory {}",
                target.display()
            )));
        }
        if !meta.is_dir() {
            return Err(CliError::runtime(format!(
                "profile path {} exists and is not a directory",
                target.display()
            )));
        }
    } else {
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(target).map_err(|error| {
            CliError::runtime(format!(
                "creating profile directory {}: {error}",
                target.display()
            ))
        })?;
    }

    fs::set_permissions(target, fs::Permissions::from_mode(0o700)).map_err(|error| {
        CliError::runtime(format!(
            "setting 0700 permissions on profile directory {}: {error}",
            target.display()
        ))
    })?;
    verify_private_directory(target)
}

fn verify_private_directory(path: &Path) -> Result<(), CliError> {
    let meta = fs::symlink_metadata(path).map_err(|error| {
        CliError::runtime(format!(
            "inspecting profile directory {}: {error}",
            path.display()
        ))
    })?;
    let euid = unsafe { libc::geteuid() };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(CliError::runtime(format!(
            "profile path {} must be a real directory, not a symlink",
            path.display()
        )));
    }
    if meta.uid() != euid {
        return Err(CliError::runtime(format!(
            "profile directory {} is owned by uid {}, expected effective uid {euid}",
            path.display(),
            meta.uid()
        )));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(CliError::runtime(format!(
            "profile directory {} must have mode 0700 (found {:04o})",
            path.display(),
            meta.mode() & 0o777
        )));
    }
    Ok(())
}

fn verify_socket_path_budget(profile_dir: &Path) -> Result<(), CliError> {
    let worst_socket = profile_dir.join("control").join(SOCKET_SUFFIX_RESERVE);
    let max_bytes = nagoya::reactor::UNIX_PATH_CAPACITY.saturating_sub(1);
    let actual_bytes = worst_socket.as_os_str().len();
    if actual_bytes > max_bytes {
        return Err(CliError::usage(format!(
            "profile path {} is too long for Unix-domain control socket ({} bytes > {max_bytes} max); pass a shorter --profile directory",
            profile_dir.display(),
            actual_bytes
        )));
    }
    Ok(())
}

pub async fn ensure_session(
    reactor_handle: &nagoya::reactor::Handle,
    profile_dir: &Path,
    adapter: &SiteAdapter,
    headless_override: Option<&Path>,
    timeout: Duration,
) -> Result<AttachedSession, CliError> {
    if let Some(existing) = read_session_record(profile_dir)? {
        match try_reattach(profile_dir, &existing, timeout).await {
            Ok(client) => {
                return Ok(AttachedSession {
                    client,
                    record: existing,
                    reattached: true,
                });
            }
            Err(reason) => {
                eprintln!(
                    "chuzz-agent: discarding unreachable session in {} ({reason}); starting a fresh chuzz-headless",
                    profile_dir.display()
                );
                let _ = remove_session_record(profile_dir);
            }
        }
    }

    spawn_session(
        reactor_handle,
        profile_dir,
        adapter,
        headless_override,
        timeout,
    )
    .await
}

async fn try_reattach(
    profile_dir: &Path,
    record: &SessionRecord,
    timeout: Duration,
) -> Result<Client, String> {
    if !pid_may_exist(record.pid) {
        return Err(format!("pid {} is no longer running", record.pid));
    }
    let descriptor_file = Path::new(&record.descriptor_path);
    let canonical_descriptor = descriptor_file
        .canonicalize()
        .map_err(|error| format!("resolving descriptor {}: {error}", record.descriptor_path))?;
    let expected_control_dir = profile_dir.join("control");
    if !canonical_descriptor.starts_with(&expected_control_dir) {
        return Err(format!(
            "descriptor {} lies outside profile control directory {}",
            canonical_descriptor.display(),
            expected_control_dir.display()
        ));
    }

    let descriptor = discover(Some(&record.descriptor_path))
        .map_err(|error| format!("validating descriptor: {error}"))?;
    if descriptor.descriptor.pid != record.pid {
        return Err(format!(
            "descriptor pid {} does not match recorded pid {}",
            descriptor.descriptor.pid, record.pid
        ));
    }

    let mut client = connect_and_initialize(&descriptor.socket_path(), timeout)
        .await
        .map_err(|error| error.message)?;
    let _ = &mut client;
    Ok(client)
}

async fn spawn_session(
    reactor_handle: &nagoya::reactor::Handle,
    profile_dir: &Path,
    adapter: &SiteAdapter,
    headless_override: Option<&Path>,
    timeout: Duration,
) -> Result<AttachedSession, CliError> {
    let headless_bin = resolve_headless_binary(headless_override)?;
    let stderr_log = open_private_append(&profile_dir.join(HEADLESS_LOG_FILE_NAME))?;
    let temp_dir = profile_dir.join("tmp");
    ensure_private_profile_dir(&temp_dir)?;

    let mut command = nagoya::process::Command::new(&headless_bin);
    command
        .arg(adapter.url)
        .env("CHUZZ_HEADLESS_MODE", "qa")
        .env("CHUZZ_PROFILE_DIR", profile_dir)
        .env("CHUZZ_CACHE_DIR", profile_dir)
        .env("TMPDIR", &temp_dir)
        .stdin(nagoya::process::Stdio::null())
        .stdout(nagoya::process::Stdio::piped())
        .stderr(nagoya::process::Stdio::from(stderr_log))
        .kill_on_drop(false)
        .process_group(0);

    let mut child = command.spawn(reactor_handle).map_err(|error| {
        CliError::runtime(format!("spawning {}: {error}", headless_bin.display()))
    })?;
    let pid = child
        .id()
        .ok_or_else(|| CliError::runtime("spawned chuzz-headless has no live pid"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| CliError::runtime("chuzz-headless stdout pipe missing"))?;

    let announced =
        match nagoya::timeout(timeout, chuzz::headless_io::read_announcement(stdout)).await {
            Ok(Ok(line)) => line.trim().to_owned(),
            Ok(Err(error)) => {
                let _ = child.start_kill();
                return Err(CliError::runtime(format!(
                    "{error} (see {})",
                    profile_dir.join(HEADLESS_LOG_FILE_NAME).display()
                )));
            }
            Err(_) => {
                let _ = child.start_kill();
                return Err(CliError::timeout(format!(
                    "timed out after {} ms waiting for chuzz-headless descriptor announcement",
                    timeout.as_millis()
                )));
            }
        };

    let descriptor = discover(Some(&announced)).map_err(|error| {
        CliError::runtime(format!(
            "validating announced descriptor {announced}: {error}"
        ))
    })?;
    let canonical_descriptor = descriptor
        .path
        .canonicalize()
        .map_err(|error| CliError::runtime(format!("resolving announced descriptor: {error}")))?;
    if !canonical_descriptor.starts_with(profile_dir.join("control")) {
        let _ = child.start_kill();
        return Err(CliError::runtime(format!(
            "announced descriptor {} is outside profile control directory",
            canonical_descriptor.display()
        )));
    }

    let client = match connect_and_initialize(&descriptor.socket_path(), timeout).await {
        Ok(client) => client,
        Err(error) => {
            let _ = child.start_kill();
            return Err(error);
        }
    };

    let record = SessionRecord {
        site: adapter.name.to_owned(),
        pid,
        descriptor_path: canonical_descriptor.display().to_string(),
        initial_url: adapter.url.to_owned(),
    };
    write_session_record(profile_dir, &record)?;

    // Detach child handle without SIGKILL (`kill_on_drop(false)`), keeping the
    // headless host alive across CLI invocations.
    drop(child);

    Ok(AttachedSession {
        client,
        record,
        reattached: false,
    })
}

async fn connect_and_initialize(socket_path: &Path, timeout: Duration) -> Result<Client, CliError> {
    let mut client = match nagoya::timeout(timeout, Client::connect(socket_path)).await {
        Ok(Ok(client)) => client,
        Ok(Err(error)) => {
            return Err(CliError::runtime(format!(
                "connecting to control socket {}: {error}",
                socket_path.display()
            )));
        }
        Err(_) => {
            return Err(CliError::timeout(format!(
                "timed out connecting to control socket {}",
                socket_path.display()
            )));
        }
    };
    client.set_request_timeout(timeout);
    let init = match nagoya::timeout(timeout, client.initialize()).await {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => return Err(classify_client_error("initialize", &error.to_string())),
        Err(_) => {
            return Err(CliError::timeout(format!(
                "timed out during MCP initialize on {}",
                socket_path.display()
            )));
        }
    };
    // `Client::initialize` returns the whole JSON-RPC envelope, not its `result`.
    let server_name = init
        .get("result")
        .and_then(|result| result.get("serverInfo"))
        .and_then(|info| info.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if server_name != "chuzz-headless" {
        return Err(CliError::runtime(format!(
            "unexpected control peer serverInfo.name '{server_name}' (expected 'chuzz-headless'); initialize returned {init}"
        )));
    }
    Ok(client)
}

pub async fn wait_for_idle(client: &mut Client, timeout: Duration) -> Result<(), CliError> {
    match nagoya::timeout(
        timeout,
        client.diagnostics(&DiagnosticsRequest::WaitForIdle),
    )
    .await
    {
        Ok(Ok(answer)) => match answer.response {
            DebugResponse::Idle(_) => Ok(()),
            other => Err(CliError::runtime(format!(
                "unexpected waitForIdle response: {other:?}"
            ))),
        },
        Ok(Err(error)) => Err(classify_client_error("waitForIdle", &error.to_string())),
        Err(_) => Err(CliError::timeout(format!(
            "waitForIdle timed out after {} ms",
            timeout.as_millis()
        ))),
    }
}

pub async fn navigate(client: &mut Client, url: &str, timeout: Duration) -> Result<(), CliError> {
    let request = AgentControlRequest::Navigate {
        url: url.to_owned(),
    };
    match nagoya::timeout(timeout, client.agent(&request)).await {
        Ok(Ok(answer)) => match answer.response {
            DebugResponse::Ack => Ok(()),
            other => Err(CliError::runtime(format!(
                "unexpected navigate response: {other:?}"
            ))),
        },
        Ok(Err(error)) => Err(classify_client_error("navigate", &error.to_string())),
        Err(_) => Err(CliError::timeout(format!(
            "navigate timed out after {} ms",
            timeout.as_millis()
        ))),
    }
}

pub async fn evaluate(
    client: &mut Client,
    script: String,
    timeout: Duration,
) -> Result<serde_json::Value, CliError> {
    let request = DiagnosticsRequest::Evaluate { script };
    match nagoya::timeout(timeout, client.diagnostics(&request)).await {
        Ok(Ok(answer)) => match answer.response {
            DebugResponse::Evaluated(value) => Ok(value),
            other => Err(CliError::runtime(format!(
                "unexpected evaluate response: {other:?}"
            ))),
        },
        Ok(Err(error)) => Err(classify_client_error("evaluate", &error.to_string())),
        Err(_) => Err(CliError::timeout(format!(
            "evaluate timed out after {} ms",
            timeout.as_millis()
        ))),
    }
}

fn classify_client_error(operation: &str, detail: &str) -> CliError {
    if detail.contains("timed out") {
        CliError::timeout(format!("{operation}: {detail}"))
    } else {
        CliError::runtime(format!("{operation}: {detail}"))
    }
}

pub fn logout_session(profile_dir: &Path) -> Result<bool, CliError> {
    let mut stopped = false;
    if let Some(record) = read_session_record(profile_dir)? {
        let descriptor_matches = discover(Some(&record.descriptor_path))
            .ok()
            .is_some_and(|desc| desc.descriptor.pid == record.pid);
        if descriptor_matches
            && pid_may_exist(record.pid)
            && let Ok(pid) = i32::try_from(record.pid)
            && pid > 1
        {
            let rc = unsafe { libc::kill(pid, libc::SIGTERM) };
            if rc == 0 {
                stopped = true;
            }
        }
        let _ = fs::remove_file(&record.descriptor_path);
        let sock = Path::new(&record.descriptor_path).with_extension("sock");
        let _ = fs::remove_file(sock);
    }
    remove_session_record(profile_dir)?;
    let cookies_dir = profile_dir.join("cookies");
    if cookies_dir.exists() {
        fs::remove_dir_all(&cookies_dir).map_err(|error| {
            CliError::runtime(format!(
                "removing cookie store {}: {error}",
                cookies_dir.display()
            ))
        })?;
    }
    let local_storage_file = profile_dir.join("local-storage.json");
    if local_storage_file.exists() {
        fs::remove_file(&local_storage_file).map_err(|error| {
            CliError::runtime(format!(
                "removing localStorage {}: {error}",
                local_storage_file.display()
            ))
        })?;
    }
    Ok(stopped)
}

fn resolve_headless_binary(explicit: Option<&Path>) -> Result<PathBuf, CliError> {
    if let Some(path) = explicit {
        return validate_executable(path);
    }
    if let Some(env_path) = std::env::var_os("CHUZZ_HEADLESS_BIN") {
        return validate_executable(&PathBuf::from(env_path));
    }
    if let Ok(current) = std::env::current_exe()
        && let Some(parent) = current.parent()
    {
        let sibling = parent.join("chuzz-headless");
        if sibling.is_file() {
            return validate_executable(&sibling);
        }
    }
    Err(CliError::runtime(
        "could not locate sibling 'chuzz-headless' binary; build chuzz-headless or pass --headless-bin <PATH>",
    ))
}

fn validate_executable(path: &Path) -> Result<PathBuf, CliError> {
    let canonical = path.canonicalize().map_err(|error| {
        CliError::runtime(format!(
            "locating chuzz-headless executable {}: {error}",
            path.display()
        ))
    })?;
    let meta = fs::metadata(&canonical).map_err(|error| {
        CliError::runtime(format!(
            "inspecting chuzz-headless executable {}: {error}",
            canonical.display()
        ))
    })?;
    if !meta.is_file() || meta.mode() & 0o111 == 0 {
        return Err(CliError::runtime(format!(
            "{} is not an executable file",
            canonical.display()
        )));
    }
    Ok(canonical)
}

fn open_private_append(path: &Path) -> Result<fs::File, CliError> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(CliError::runtime(format!(
            "refusing symlinked log file {}",
            path.display()
        )));
    }
    let mut options = OpenOptions::new();
    options
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW);
    let file = options
        .open(path)
        .map_err(|error| CliError::runtime(format!("opening {}: {error}", path.display())))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|error| {
        CliError::runtime(format!("setting 0600 on {}: {error}", path.display()))
    })?;
    Ok(file)
}

fn read_session_record(profile_dir: &Path) -> Result<Option<SessionRecord>, CliError> {
    let path = profile_dir.join(SESSION_FILE_NAME);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CliError::runtime(format!(
                "inspecting session file {}: {error}",
                path.display()
            )));
        }
    };
    let euid = unsafe { libc::geteuid() };
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || meta.uid() != euid
        || meta.mode() & 0o077 != 0
    {
        return Err(CliError::runtime(format!(
            "session file {} must be a 0600 regular file owned by uid {euid}",
            path.display()
        )));
    }
    let text = fs::read_to_string(&path).map_err(|error| {
        CliError::runtime(format!("reading session file {}: {error}", path.display()))
    })?;
    match serde_json::from_str::<SessionRecord>(&text) {
        Ok(record) => Ok(Some(record)),
        Err(_) => {
            let _ = fs::remove_file(&path);
            Ok(None)
        }
    }
}

fn write_session_record(profile_dir: &Path, record: &SessionRecord) -> Result<(), CliError> {
    let temp_path = profile_dir.join(SESSION_TEMP_FILE_NAME);
    let final_path = profile_dir.join(SESSION_FILE_NAME);
    let _ = fs::remove_file(&temp_path);
    let payload = serde_json::to_vec_pretty(record)
        .map_err(|error| CliError::runtime(format!("encoding session file: {error}")))?;
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW);
    let mut file = options.open(&temp_path).map_err(|error| {
        CliError::runtime(format!(
            "creating session temp file {}: {error}",
            temp_path.display()
        ))
    })?;
    file.write_all(&payload).map_err(|error| {
        CliError::runtime(format!(
            "writing session temp file {}: {error}",
            temp_path.display()
        ))
    })?;
    file.sync_all().map_err(|error| {
        CliError::runtime(format!(
            "syncing session temp file {}: {error}",
            temp_path.display()
        ))
    })?;
    drop(file);
    fs::rename(&temp_path, &final_path).map_err(|error| {
        CliError::runtime(format!(
            "committing session file {}: {error}",
            final_path.display()
        ))
    })
}

fn remove_session_record(profile_dir: &Path) -> Result<(), CliError> {
    let path = profile_dir.join(SESSION_FILE_NAME);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(CliError::runtime(format!(
            "removing session file {}: {error}",
            path.display()
        ))),
    }
}

fn pid_may_exist(pid: u32) -> bool {
    let Ok(raw_pid) = i32::try_from(pid) else {
        return false;
    };
    if raw_pid <= 1 {
        return false;
    }
    let rc = unsafe { libc::kill(raw_pid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}
