pub mod adapter;
pub mod args;
#[cfg(unix)]
pub mod session;

use adapter::{SiteAdapter, find_adapter, known_adapter_names};
use args::{AskCommand, CliInvocation, Command, OutputMode, ParseOutcome, parse_args, read_prompt};
use serde::{Deserialize, Serialize};

pub const EXIT_OK: i32 = 0;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_NOT_SIGNED_IN: i32 = 3;
pub const EXIT_TIMEOUT: i32 = 4;
pub const EXIT_RUNTIME: i32 = 5;
pub const EXIT_INTERRUPTED: i32 = 130;

#[derive(Debug)]
pub struct CliError {
    pub code: i32,
    pub message: String,
}

impl CliError {
    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            code: EXIT_USAGE,
            message: message.into(),
        }
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self {
            code: EXIT_TIMEOUT,
            message: message.into(),
        }
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self {
            code: EXIT_RUNTIME,
            message: message.into(),
        }
    }

    pub fn interrupted() -> Self {
        Self {
            code: EXIT_INTERRUPTED,
            message: "interrupted".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PageProbe {
    title: String,
    href: String,
    ready_state: String,
    editor_present: bool,
    matched_editor_selector: Option<String>,
    matched_send_selector: Option<String>,
    matched_busy_selector: Option<String>,
    matched_sign_in_selector: Option<String>,
    #[serde(default)]
    matched_account_evidence: Option<String>,
}

/// Sign-in state from positive evidence only. `Unknown` is never treated as
/// signed in.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum AuthState {
    SignedIn,
    SignedOut,
    Unknown,
}

impl AuthState {
    fn as_str(self) -> &'static str {
        match self {
            Self::SignedIn => "signed_in",
            Self::SignedOut => "signed_out",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug)]
struct AuthStatus {
    state: AuthState,
    reason: String,
}

impl AuthStatus {
    fn new(state: AuthState, reason: impl Into<String>) -> Self {
        Self {
            state,
            reason: reason.into(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusReport {
    site: String,
    adapter_url: String,
    profile_dir: String,
    descriptor_path: String,
    pid: u32,
    reattached: bool,
    signed_in: bool,
    auth_state: AuthState,
    auth_reason: String,
    title: String,
    href: String,
    ready_state: String,
    editor_present: bool,
    matched_editor_selector: Option<String>,
    matched_send_selector: Option<String>,
    matched_busy_selector: Option<String>,
    matched_sign_in_selector: Option<String>,
    matched_account_evidence: Option<String>,
}

#[cfg(unix)]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LogoutReport {
    site: String,
    action: &'static str,
    profile_dir: String,
    stopped_previous_host: bool,
    kept_data: bool,
    removed: Vec<session::RemovedEntry>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionReport {
    site: String,
    action: &'static str,
    profile_dir: String,
    descriptor_path: Option<String>,
    pid: Option<u32>,
    href: Option<String>,
    stopped_previous_host: bool,
}

pub fn run_from_env() -> i32 {
    let parsed = match parse_args(std::env::args()) {
        Ok(ParseOutcome::Help(text)) => {
            println!("{text}");
            return EXIT_OK;
        }
        Ok(ParseOutcome::Run(invocation)) => invocation,
        Err(message) => {
            eprintln!("chuzz-agent: {message}");
            return EXIT_USAGE;
        }
    };

    match execute(parsed) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("chuzz-agent: {}", error.message);
            error.code
        }
    }
}

#[cfg(not(unix))]
fn execute(_invocation: CliInvocation) -> Result<i32, CliError> {
    Err(CliError::runtime(
        "chuzz-agent requires Unix-domain control sockets and is supported on Unix platforms only",
    ))
}

#[cfg(unix)]
fn execute(invocation: CliInvocation) -> Result<i32, CliError> {
    let Some(adapter) = find_adapter(&invocation.site) else {
        let known = known_adapter_names().join(", ");
        return Err(CliError::usage(format!(
            "unknown site '{}'; available site adapters: {known}",
            invocation.site
        )));
    };

    // Validate prompt arguments synchronously before touching the host session so
    // bad --file paths or empty prompts exit with code 2 immediately.
    let resolved_prompt = match &invocation.command {
        Command::Ask(ask) => Some(read_prompt(&ask.prompt).map_err(CliError::usage)?),
        _ => None,
    };

    let reactor = nagoya::reactor::Reactor::start()
        .map_err(|error| CliError::runtime(format!("starting nagoya reactor: {error}")))?;
    let handle = reactor.handle();
    let mut sigint = nagoya::signal::Signal::new(nagoya::signal::SignalKind::interrupt(), &handle)
        .map_err(|error| CliError::runtime(format!("installing SIGINT handler: {error:?}")))?;

    nagoya::block_on(async move {
        let work = run_command(&handle, adapter, &invocation, resolved_prompt);
        race_interrupt(work, &mut sigint).await
    })
}

#[cfg(unix)]
async fn race_interrupt<T, F>(future: F, sigint: &mut nagoya::signal::Signal) -> Result<T, CliError>
where
    F: std::future::Future<Output = Result<T, CliError>>,
{
    let mut future = std::pin::pin!(future);
    let mut interrupt = std::pin::pin!(sigint.recv());
    std::future::poll_fn(|cx| {
        if std::future::Future::poll(interrupt.as_mut(), cx).is_ready() {
            return std::task::Poll::Ready(Err(CliError::interrupted()));
        }
        std::future::Future::poll(future.as_mut(), cx)
    })
    .await
}

#[cfg(unix)]
async fn run_command(
    reactor_handle: &nagoya::reactor::Handle,
    adapter: &'static SiteAdapter,
    invocation: &CliInvocation,
    resolved_prompt: Option<String>,
) -> Result<i32, CliError> {
    let profile_dir =
        session::resolve_profile_dir(adapter.name, invocation.profile_override.as_deref())?;

    match &invocation.command {
        Command::Logout { output, keep_data } => {
            let outcome = session::logout_session(&profile_dir, *keep_data)?;
            let report = LogoutReport {
                site: adapter.name.to_owned(),
                action: "logout",
                profile_dir: profile_dir.display().to_string(),
                stopped_previous_host: outcome.stopped,
                kept_data: *keep_data,
                removed: outcome.removed,
            };
            print_logout_report(*output, &report)?;
            Ok(EXIT_OK)
        }
        Command::Status { output } => {
            let mut attached = session::ensure_session(
                reactor_handle,
                &profile_dir,
                adapter,
                invocation.headless_bin.as_deref(),
                invocation.timeout,
            )
            .await?;
            session::wait_for_idle(&mut attached.client, invocation.timeout).await?;
            let probe = probe_page(&mut attached.client, adapter, invocation.timeout).await?;
            let auth = classify_auth(adapter, &probe);
            let signed_in = auth.state == AuthState::SignedIn;
            let report = StatusReport {
                site: adapter.name.to_owned(),
                adapter_url: adapter.url.to_owned(),
                profile_dir: profile_dir.display().to_string(),
                descriptor_path: attached.record.descriptor_path.clone(),
                pid: attached.record.pid,
                reattached: attached.reattached,
                signed_in,
                auth_state: auth.state,
                auth_reason: auth.reason,
                title: probe.title,
                href: probe.href,
                ready_state: probe.ready_state,
                editor_present: probe.editor_present,
                matched_editor_selector: probe.matched_editor_selector,
                matched_send_selector: probe.matched_send_selector,
                matched_busy_selector: probe.matched_busy_selector,
                matched_sign_in_selector: probe.matched_sign_in_selector,
                matched_account_evidence: probe.matched_account_evidence,
            };
            print_status_report(*output, &report)?;
            if signed_in {
                Ok(EXIT_OK)
            } else {
                Ok(EXIT_NOT_SIGNED_IN)
            }
        }
        Command::Login { output } => {
            let mut attached = session::ensure_session(
                reactor_handle,
                &profile_dir,
                adapter,
                invocation.headless_bin.as_deref(),
                invocation.timeout,
            )
            .await?;
            session::wait_for_idle(&mut attached.client, invocation.timeout).await?;
            let probe = probe_page(&mut attached.client, adapter, invocation.timeout).await?;
            let auth = classify_auth(adapter, &probe);
            let signed_in = auth.state == AuthState::SignedIn;
            let report = StatusReport {
                site: adapter.name.to_owned(),
                adapter_url: adapter.url.to_owned(),
                profile_dir: profile_dir.display().to_string(),
                descriptor_path: attached.record.descriptor_path.clone(),
                pid: attached.record.pid,
                reattached: attached.reattached,
                signed_in,
                auth_state: auth.state,
                auth_reason: auth.reason,
                title: probe.title,
                href: probe.href,
                ready_state: probe.ready_state,
                editor_present: probe.editor_present,
                matched_editor_selector: probe.matched_editor_selector,
                matched_send_selector: probe.matched_send_selector,
                matched_busy_selector: probe.matched_busy_selector,
                matched_sign_in_selector: probe.matched_sign_in_selector,
                matched_account_evidence: probe.matched_account_evidence,
            };
            print_status_report(*output, &report)?;
            if signed_in {
                Ok(EXIT_OK)
            } else {
                eprintln!(
                    "chuzz-agent: profile {} is {} at {} ({}); authenticate in chuzz-gui with CHUZZ_PROFILE_DIR={} and CHUZZ_CACHE_DIR={} or drive the sign-in flow over descriptor {}",
                    profile_dir.display(),
                    report.auth_state.as_str(),
                    report.href,
                    report.auth_reason,
                    profile_dir.display(),
                    profile_dir.display(),
                    attached.record.descriptor_path
                );
                Ok(EXIT_NOT_SIGNED_IN)
            }
        }
        Command::New { output } => {
            let mut attached = session::ensure_session(
                reactor_handle,
                &profile_dir,
                adapter,
                invocation.headless_bin.as_deref(),
                invocation.timeout,
            )
            .await?;
            session::navigate(&mut attached.client, adapter.url, invocation.timeout).await?;
            session::wait_for_idle(&mut attached.client, invocation.timeout).await?;
            let probe = probe_page(&mut attached.client, adapter, invocation.timeout).await?;
            let report = ActionReport {
                site: adapter.name.to_owned(),
                action: "new",
                profile_dir: profile_dir.display().to_string(),
                descriptor_path: Some(attached.record.descriptor_path),
                pid: Some(attached.record.pid),
                href: Some(probe.href),
                stopped_previous_host: false,
            };
            print_action_report(*output, &report)?;
            Ok(EXIT_OK)
        }
        Command::Ask(ask) => {
            run_ask_stub(
                reactor_handle,
                &profile_dir,
                adapter,
                invocation,
                ask,
                resolved_prompt.as_deref().unwrap_or(""),
            )
            .await
        }
    }
}

#[cfg(unix)]
async fn run_ask_stub(
    reactor_handle: &nagoya::reactor::Handle,
    profile_dir: &std::path::Path,
    adapter: &'static SiteAdapter,
    invocation: &CliInvocation,
    ask: &AskCommand,
    prompt: &str,
) -> Result<i32, CliError> {
    let mut attached = session::ensure_session(
        reactor_handle,
        profile_dir,
        adapter,
        invocation.headless_bin.as_deref(),
        invocation.timeout,
    )
    .await?;
    session::wait_for_idle(&mut attached.client, invocation.timeout).await?;
    let probe = probe_page(&mut attached.client, adapter, invocation.timeout).await?;
    if !classify_signed_in(adapter, &probe) {
        eprintln!(
            "chuzz-agent: not signed in to {} in profile {}; run `chuzz-agent {} login` first",
            adapter.name,
            profile_dir.display(),
            adapter.name
        );
        return Ok(EXIT_NOT_SIGNED_IN);
    }
    let mode = match (ask.output, ask.stream) {
        (OutputMode::Json, true) => "json+stream",
        (OutputMode::Json, false) => "json",
        (OutputMode::Text, true) => "text+stream",
        (OutputMode::Text, false) => "text",
    };
    Err(CliError::runtime(format!(
        "ask is not implemented yet ({} bytes prepared for site '{}', mode {mode}): missing contenteditable prompt insertion (blitz-control-protocol SetValue rejects contenteditable with notEditable and blitz-dom InputCommand::Key has no contenteditable text-insertion default action), send-button dispatch, and busy/response completion polling",
        prompt.len(),
        adapter.name
    )))
}

#[cfg(unix)]
async fn probe_page(
    client: &mut blitz_control_protocol::client::Client,
    adapter: &SiteAdapter,
    timeout: std::time::Duration,
) -> Result<PageProbe, CliError> {
    let editors_json = serde_json::to_string(adapter.editor_selectors)
        .map_err(|error| CliError::runtime(format!("encoding editor selectors: {error}")))?;
    let sends_json = serde_json::to_string(adapter.send_selectors)
        .map_err(|error| CliError::runtime(format!("encoding send selectors: {error}")))?;
    let busy_json = serde_json::to_string(adapter.busy_selectors)
        .map_err(|error| CliError::runtime(format!("encoding busy selectors: {error}")))?;
    let sign_in_json = serde_json::to_string(adapter.sign_in_selectors)
        .map_err(|error| CliError::runtime(format!("encoding sign-in selectors: {error}")))?;
    let account_json = serde_json::to_string(adapter.account_selectors)
        .map_err(|error| CliError::runtime(format!("encoding account selectors: {error}")))?;
    let prefixes_json = serde_json::to_string(adapter.account_label_prefixes)
        .map_err(|error| CliError::runtime(format!("encoding account label prefixes: {error}")))?;

    let script = format!(
        "(function() {{\
            function firstMatch(list) {{\
                for (var i = 0; i < list.length; i++) {{\
                    try {{\
                        if (document.querySelector(list[i])) return list[i];\
                    }} catch (_e) {{}}\
                }}\
                return null;\
            }}\
            function visible(el, dflt) {{\
                try {{\
                    for (var n = el; n && n.nodeType === 1; n = n.parentElement) {{\
                        if (n.hidden || n.getAttribute('aria-hidden') === 'true') return false;\
                        if (typeof getComputedStyle === 'function') {{\
                            var s = getComputedStyle(n);\
                            if (s && (s.display === 'none' || s.visibility === 'hidden')) return false;\
                        }}\
                    }}\
                    return true;\
                }} catch (_e) {{ return dflt; }}\
            }}\
            function firstVisible(list, dflt) {{\
                for (var i = 0; i < list.length; i++) {{\
                    try {{\
                        var found = document.querySelectorAll(list[i]);\
                        for (var j = 0; j < found.length; j++) {{\
                            if (visible(found[j], dflt)) return list[i];\
                        }}\
                    }} catch (_e) {{}}\
                }}\
                return null;\
            }}\
            function accountEvidence(selectors, prefixes) {{\
                var sel = firstVisible(selectors, false);\
                if (sel !== null) return sel;\
                var labelled = document.querySelectorAll('[aria-label]');\
                for (var i = 0; i < labelled.length; i++) {{\
                    var label = String(labelled[i].getAttribute('aria-label') || '');\
                    var lower = label.toLowerCase();\
                    for (var k = 0; k < prefixes.length; k++) {{\
                        var at = lower.indexOf(String(prefixes[k]).toLowerCase());\
                        if (at < 0) continue;\
                        var rest = label.slice(at + prefixes[k].length).trim();\
                        if (rest.length > 1 && ':(-'.indexOf(rest.charAt(0)) >= 0 && rest.slice(1).trim().length > 0 && visible(labelled[i], false)) return 'aria-label:' + prefixes[k];\
                    }}\
                }}\
                return null;\
            }}\
            var editor = firstMatch({editors_json});\
            var send = firstMatch({sends_json});\
            var busy = firstMatch({busy_json});\
            var signIn = firstVisible({sign_in_json}, true);\
            var account = accountEvidence({account_json}, {prefixes_json});\
            return {{\
                title: String(document.title || ''),\
                href: String(location.href || ''),\
                readyState: String(document.readyState || ''),\
                editorPresent: editor !== null,\
                matchedEditorSelector: editor,\
                matchedSendSelector: send,\
                matchedBusySelector: busy,\
                matchedSignInSelector: signIn,\
                matchedAccountEvidence: account\
            }};\
        }})()"
    );

    let value = session::evaluate(client, script, timeout).await?;
    serde_json::from_value::<PageProbe>(value)
        .map_err(|error| CliError::runtime(format!("decoding page status probe: {error}")))
}

/// True only for positive evidence of a signed-in session. Unknown is not
/// signed in.
fn classify_signed_in(adapter: &SiteAdapter, probe: &PageProbe) -> bool {
    classify_auth(adapter, probe).state == AuthState::SignedIn
}

/// Signed in only when the page is on the adapter's own host, shows account
/// evidence and has no visible sign-in control. The prompt editor says nothing
/// about auth: signed-out users see it too.
fn classify_auth(adapter: &SiteAdapter, probe: &PageProbe) -> AuthStatus {
    let page_host = url::Url::parse(&probe.href)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase));
    let Some(page_host) = page_host else {
        return AuthStatus::new(AuthState::Unknown, "page has no host in its URL");
    };
    if adapter
        .signed_out_hosts
        .iter()
        .any(|candidate| page_host.eq_ignore_ascii_case(candidate))
    {
        return AuthStatus::new(
            AuthState::SignedOut,
            format!("page is on sign-in host {page_host}"),
        );
    }
    let home_host = url::Url::parse(adapter.url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase));
    if home_host.as_deref() != Some(page_host.as_str()) {
        return AuthStatus::new(
            AuthState::Unknown,
            format!(
                "page host {page_host} is not {}",
                home_host.as_deref().unwrap_or("the site host")
            ),
        );
    }
    if let Some(selector) = &probe.matched_sign_in_selector {
        return AuthStatus::new(
            AuthState::SignedOut,
            format!("visible sign-in control matched {selector}"),
        );
    }
    if let Some(evidence) = &probe.matched_account_evidence {
        return AuthStatus::new(
            AuthState::SignedIn,
            format!("account control present ({evidence}) and no visible sign-in control"),
        );
    }
    AuthStatus::new(
        AuthState::Unknown,
        format!(
            "no visible sign-in control and no account evidence (prompt editor present: {})",
            probe.editor_present
        ),
    )
}

fn print_status_report(mode: OutputMode, report: &StatusReport) -> Result<(), CliError> {
    match mode {
        OutputMode::Json => {
            let line = serde_json::to_string_pretty(report)
                .map_err(|error| CliError::runtime(format!("serializing status JSON: {error}")))?;
            println!("{line}");
        }
        OutputMode::Text => {
            println!("site: {}", report.site);
            println!("profile: {}", report.profile_dir);
            println!("descriptor: {}", report.descriptor_path);
            println!("pid: {}", report.pid);
            println!(
                "session: {}",
                if report.reattached {
                    "reattached"
                } else {
                    "spawned"
                }
            );
            println!("href: {}", report.href);
            println!("title: {}", report.title);
            println!("ready_state: {}", report.ready_state);
            println!("editor_present: {}", report.editor_present);
            if let Some(selector) = &report.matched_editor_selector {
                println!("editor_selector: {selector}");
            }
            println!("auth: {}", report.auth_state.as_str());
            println!("auth_reason: {}", report.auth_reason);
            println!("signed_in: {}", report.signed_in);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn print_logout_report(mode: OutputMode, report: &LogoutReport) -> Result<(), CliError> {
    match mode {
        OutputMode::Json => {
            let line = serde_json::to_string_pretty(report)
                .map_err(|error| CliError::runtime(format!("serializing report JSON: {error}")))?;
            println!("{line}");
        }
        OutputMode::Text => {
            println!("site: {}", report.site);
            println!("action: logout");
            println!("profile: {}", report.profile_dir);
            println!("stopped_host: {}", report.stopped_previous_host);
            if report.kept_data {
                println!("removed: nothing (--keep-data); cookies and site storage kept");
            } else if report.removed.is_empty() {
                println!("removed: nothing (no cookies or site storage found)");
            } else {
                for entry in &report.removed {
                    println!("removed: {} ({} files)", entry.path, entry.files);
                }
            }
        }
    }
    Ok(())
}

fn print_action_report(mode: OutputMode, report: &ActionReport) -> Result<(), CliError> {
    match mode {
        OutputMode::Json => {
            let line = serde_json::to_string_pretty(report)
                .map_err(|error| CliError::runtime(format!("serializing report JSON: {error}")))?;
            println!("{line}");
        }
        OutputMode::Text => {
            println!("site: {}", report.site);
            println!("action: {}", report.action);
            println!("profile: {}", report.profile_dir);
            if let Some(descriptor) = &report.descriptor_path {
                println!("descriptor: {descriptor}");
            }
            if let Some(pid) = report.pid {
                println!("pid: {pid}");
            }
            if let Some(href) = &report.href {
                println!("href: {href}");
            }
            if report.action == "logout" {
                println!("stopped_host: {}", report.stopped_previous_host);
            }
        }
    }
    Ok(())
}
