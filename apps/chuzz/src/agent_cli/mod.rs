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
    title: String,
    href: String,
    ready_state: String,
    editor_present: bool,
    matched_editor_selector: Option<String>,
    matched_send_selector: Option<String>,
    matched_busy_selector: Option<String>,
    matched_sign_in_selector: Option<String>,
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
        Command::Logout { output } => {
            let stopped = session::logout_session(&profile_dir)?;
            let report = ActionReport {
                site: adapter.name.to_owned(),
                action: "logout",
                profile_dir: profile_dir.display().to_string(),
                descriptor_path: None,
                pid: None,
                href: None,
                stopped_previous_host: stopped,
            };
            print_action_report(*output, &report)?;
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
            let signed_in = classify_signed_in(adapter, &probe);
            let report = StatusReport {
                site: adapter.name.to_owned(),
                adapter_url: adapter.url.to_owned(),
                profile_dir: profile_dir.display().to_string(),
                descriptor_path: attached.record.descriptor_path.clone(),
                pid: attached.record.pid,
                reattached: attached.reattached,
                signed_in,
                title: probe.title,
                href: probe.href,
                ready_state: probe.ready_state,
                editor_present: probe.editor_present,
                matched_editor_selector: probe.matched_editor_selector,
                matched_send_selector: probe.matched_send_selector,
                matched_busy_selector: probe.matched_busy_selector,
                matched_sign_in_selector: probe.matched_sign_in_selector,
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
            let signed_in = classify_signed_in(adapter, &probe);
            let report = StatusReport {
                site: adapter.name.to_owned(),
                adapter_url: adapter.url.to_owned(),
                profile_dir: profile_dir.display().to_string(),
                descriptor_path: attached.record.descriptor_path.clone(),
                pid: attached.record.pid,
                reattached: attached.reattached,
                signed_in,
                title: probe.title,
                href: probe.href,
                ready_state: probe.ready_state,
                editor_present: probe.editor_present,
                matched_editor_selector: probe.matched_editor_selector,
                matched_send_selector: probe.matched_send_selector,
                matched_busy_selector: probe.matched_busy_selector,
                matched_sign_in_selector: probe.matched_sign_in_selector,
            };
            print_status_report(*output, &report)?;
            if signed_in {
                Ok(EXIT_OK)
            } else {
                eprintln!(
                    "chuzz-agent: profile {} is not signed in at {}; authenticate in chuzz-gui with CHUZZ_PROFILE_DIR={} and CHUZZ_CACHE_DIR={} or drive the sign-in flow over descriptor {}",
                    profile_dir.display(),
                    report.href,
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
            var editor = firstMatch({editors_json});\
            var send = firstMatch({sends_json});\
            var busy = firstMatch({busy_json});\
            var signIn = firstMatch({sign_in_json});\
            return {{\
                title: String(document.title || ''),\
                href: String(location.href || ''),\
                readyState: String(document.readyState || ''),\
                editorPresent: editor !== null,\
                matchedEditorSelector: editor,\
                matchedSendSelector: send,\
                matchedBusySelector: busy,\
                matchedSignInSelector: signIn\
            }};\
        }})()"
    );

    let value = session::evaluate(client, script, timeout).await?;
    serde_json::from_value::<PageProbe>(value)
        .map_err(|error| CliError::runtime(format!("decoding page status probe: {error}")))
}

fn classify_signed_in(adapter: &SiteAdapter, probe: &PageProbe) -> bool {
    if let Ok(parsed) = url::Url::parse(&probe.href)
        && let Some(host) = parsed.host_str()
        && adapter
            .signed_out_hosts
            .iter()
            .any(|candidate| host.eq_ignore_ascii_case(candidate))
    {
        return false;
    }
    if probe.editor_present && probe.matched_sign_in_selector.is_none() {
        return true;
    }
    if probe.matched_sign_in_selector.is_some() {
        return false;
    }
    probe.editor_present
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
            println!("signed_in: {}", report.signed_in);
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
