//! `ask`: put a prompt into the site's editor, send it, wait for the reply to
//! settle and print it.
//!
//! Selectors live in the site adapter (`adapter.rs`). Page scripts only read
//! the DOM, tag the two controls the engine must target (editor, send button),
//! and insert prompt text when engine key input does not reach a
//! contenteditable editor.

use chuzz_site::SiteAdapter;
use super::args::{AskCommand, CliInvocation, OutputMode};
use super::{AuthState, CliError, EXIT_NOT_SIGNED_IN, EXIT_OK, classify_auth, probe_settled, session};
use blitz_control_protocol::client::Client;
use blitz_control_protocol::{AgentAction, AgentSnapshot, InputCommand, KeyPhase, Modifiers, SemanticNode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::io::Write;
use std::time::{Duration, Instant};

/// Reply polling cadence; "settled" means two equal polls this far apart.
const POLL_INTERVAL: Duration = Duration::from_millis(200);
/// Cadence while waiting for the send button or for the send to take.
const SEND_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// How long the send button may stay disabled after the text is in.
const SEND_READY_WAIT: Duration = Duration::from_secs(5);
/// With attachments the send button waits for their uploads too.
const UPLOAD_READY_WAIT: Duration = Duration::from_secs(60);
/// How long a send may take to show any effect before the Enter fallback.
const SEND_ACK_WAIT: Duration = Duration::from_secs(15);
/// How long a freshly loaded app may take to render its mode toggles.
const MODE_READY_WAIT: Duration = Duration::from_secs(10);
/// Idle polls with an empty reply before giving up on extraction (10 s).
const EMPTY_IDLE_POLLS: u32 = 50;
/// Longest prompt typed one key at a time; longer ones go in chunks.
const KEY_PATH_MAX_CHARS: usize = 256;
/// Prompt bytes per page text insertion call.
const CHUNK_MAX_BYTES: usize = 4096;
/// Attribute the page scripts set so the semantic tree can name the control.
const TAG_ATTR: &str = "data-chuzz-agent";

// Shared page helpers. `__SELECTORS__` becomes the adapter's selector table.
const HELPERS_JS: &str = r#"
var S = __SELECTORS__;
function all(sel, root) {
  try { return Array.prototype.slice.call((root || document).querySelectorAll(sel)); } catch (_e) { return []; }
}
function first(list, root) {
  for (var i = 0; i < list.length; i++) { var n = all(list[i], root); if (n.length) return n[0]; }
  return null;
}
function textOf(el) {
  if (!el) return '';
  var t = el.innerText;
  if (typeof t !== 'string') t = el.textContent;
  return t ? String(t) : '';
}
function squeeze(t) { return String(t || '').replace(/[\s\u0085\u00a0\u200b\ufeff]+/g, ''); }
function tagged(name) { var n = all('[' + S.tag + '="' + name + '"]'); return n.length ? n[0] : null; }
function untag(name) { var n = all('[' + S.tag + '="' + name + '"]'); for (var i = 0; i < n.length; i++) n[i].removeAttribute(S.tag); }
function editor() { return tagged('editor') || first(S.editor); }
function counts() { var out = []; for (var i = 0; i < S.response.length; i++) out.push(all(S.response[i]).length); return out; }
function upper(node) { return String((node && node.nodeName) || '').toUpperCase(); }
function caretToEnd(el) {
  try {
    var r = document.createRange();
    r.selectNodeContents(el);
    r.collapse(false);
    var s = window.getSelection();
    s.removeAllRanges();
    s.addRange(r);
  } catch (_e) {}
}
function fireInput(el, kind) {
  var ev = null;
  try { ev = new InputEvent('input', { bubbles: true, inputType: kind }); } catch (_e) {}
  if (!ev) { try { ev = new Event('input', { bubbles: true }); } catch (_e) {} }
  if (ev) { try { el.dispatchEvent(ev); } catch (_e) {} }
}
function lastBlock(el) {
  var b = el.lastElementChild;
  if (!b || (upper(b) !== 'P' && upper(b) !== 'DIV')) { b = document.createElement('p'); el.appendChild(b); }
  return b;
}
"#;

// Tag and focus the editor. Reports how much text it already holds.
const TAG_EDITOR_JS: &str = r#"(function () {
__HELPERS__
  untag('editor');
  var el = first(S.editor);
  if (!el) return { found: false, chars: 0 };
  el.setAttribute(S.tag, 'editor');
  try { el.focus(); } catch (_e) {}
  caretToEnd(el);
  return { found: true, chars: squeeze(textOf(el)).length };
})()"#;

// The editor text without whitespace, for comparison with the prompt.
const EDITOR_TEXT_JS: &str = r#"(function () {
__HELPERS__
  var el = editor();
  return { found: el !== null, text: el ? squeeze(textOf(el)) : '' };
})()"#;

// Empty the editor with DOM node calls (never innerHTML).
const CLEAR_EDITOR_JS: &str = r#"(function () {
__HELPERS__
  var el = editor();
  if (!el) return false;
  while (el.firstChild) el.removeChild(el.firstChild);
  var p = document.createElement('p');
  p.appendChild(document.createElement('br'));
  el.appendChild(p);
  fireInput(el, 'deleteContentBackward');
  caretToEnd(el);
  return true;
})()"#;

// Insert one chunk at the end of the editor. `null` pieces are line breaks.
// Mode "auto" tries execCommand on the first piece and falls back to DOM
// text nodes; the answer names the mode so later chunks reuse it.
const INSERT_JS: &str = r#"(function () {
__HELPERS__
  var mode = __MODE__;
  var pieces = __PIECES__;
  var el = editor();
  if (!el) return { ok: false, how: 'noEditor' };
  try { el.focus(); } catch (_e) {}
  caretToEnd(el);
  var start = 0;
  if (mode === 'auto') {
    mode = 'dom';
    if (pieces.length && pieces[0] !== null && typeof document.execCommand === 'function') {
      var before = textOf(el);
      try { document.execCommand('insertText', false, pieces[0]); } catch (_e) {}
      if (textOf(el) !== before) { mode = 'execCommand'; start = 1; }
    }
  }
  for (var i = start; i < pieces.length; i++) {
    var piece = pieces[i];
    if (mode === 'execCommand') {
      var ok = false;
      try {
        ok = piece === null
          ? document.execCommand('insertParagraph', false)
          : document.execCommand('insertText', false, piece);
      } catch (_e) {}
      if (!ok) return { ok: false, how: mode };
    } else if (piece === null) {
      var p = document.createElement('p');
      p.appendChild(document.createElement('br'));
      el.appendChild(p);
    } else {
      var block = lastBlock(el);
      if (block.childNodes.length === 1 && upper(block.firstChild) === 'BR') block.removeChild(block.firstChild);
      block.appendChild(document.createTextNode(piece));
    }
  }
  if (mode === 'dom') { fireInput(el, 'insertText'); caretToEnd(el); }
  return { ok: true, how: mode };
})()"#;

// Tag the first enabled send button.
const TAG_SEND_JS: &str = r#"(function () {
__HELPERS__
  untag('send');
  for (var i = 0; i < S.send.length; i++) {
    var list = all(S.send[i]);
    for (var j = 0; j < list.length; j++) {
      var b = list[j];
      if (b.disabled || b.getAttribute('aria-disabled') === 'true') continue;
      b.setAttribute(S.tag, 'send');
      return { found: true, enabled: true };
    }
  }
  return { found: first(S.send) !== null, enabled: false };
})()"#;

// Reply state. With a baseline, the reply is the newest element of the first
// response selector whose count grew; without one, the newest existing reply
// (only its busy state matters then).
const STATE_JS: &str = r#"(function () {
__HELPERS__
  // A screen-reader live region (no box, no text) can keep aria-busy set
  // after the reply is done; only a rendered or non-empty element is work.
  function working(el) {
    var r = el.getBoundingClientRect();
    return (r.width > 0 && r.height > 0) || squeeze(el.textContent).length > 0;
  }
  // A body element can be an empty placeholder (a site may keep the reply
  // outside its markdown container): use the first one with text.
  function firstWithText(list, root) {
    for (var i = 0; i < list.length; i++) {
      var n = all(list[i], root);
      for (var j = 0; j < n.length; j++) if (squeeze(textOf(n[j])).length) return n[j];
    }
    return null;
  }
  // A reply element's text without page decoration (code block labels and
  // buttons) and, when asked, without screen-reader announcements, which
  // repeat what is already shown.
  function readable(el, quiet) {
    if (!el) return '';
    var copy = el.cloneNode(true);
    var drop = S.responseChrome.slice();
    if (quiet) drop.push('[aria-live]', '[role="status"]', '[role="alert"]', '[role="log"]');
    for (var d = 0; d < drop.length; d++) {
      var found = all(drop[d], copy);
      for (var i = 0; i < found.length; i++) if (found[i] !== copy && found[i].parentNode) found[i].parentNode.removeChild(found[i]);
    }
    return squeeze(copy.textContent).length ? textOf(copy) : textOf(el);
  }
  var base = __BASE__;
  var c = counts();
  var resp = null;
  var fresh = false;
  for (var i = 0; i < S.response.length; i++) {
    var n = all(S.response[i]);
    if (base !== null && c[i] > (base[i] || 0)) { resp = n[n.length - 1]; fresh = true; break; }
    if (base === null && resp === null && n.length) resp = n[n.length - 1];
  }
  var busy = false;
  for (var j = 0; j < S.busy.length && !busy; j++) busy = all(S.busy[j]).length > 0;
  if (resp) {
    for (var k = 0; k < S.responseBusy.length && !busy; k++) {
      busy = all(S.responseBusy[k], resp).some(working);
      if (!busy) { try { busy = resp.matches(S.responseBusy[k]) && working(resp); } catch (_e) {} }
    }
  }
  return {
    counts: c,
    fresh: fresh,
    busy: busy,
    text: fresh ? (readable(firstWithText(S.responseText, resp), false) || readable(resp, true)) : '',
    editorChars: squeeze(textOf(editor())).length,
    href: String(location.href || '')
  };
})()"#;

#[derive(Deserialize)]
struct EditorTag {
    found: bool,
    chars: u64,
}

#[derive(Deserialize)]
struct EditorText {
    found: bool,
    text: String,
}

#[derive(Deserialize)]
struct InsertResult {
    ok: bool,
    how: String,
}

#[derive(Deserialize)]
struct SendTag {
    found: bool,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageState {
    counts: Vec<u64>,
    fresh: bool,
    busy: bool,
    text: String,
    editor_chars: u64,
    href: String,
}

/// The page scripts with the adapter's selectors filled in.
struct Scripts {
    helpers: String,
}

impl Scripts {
    fn new(adapter: &SiteAdapter) -> Self {
        let table = serde_json::json!({
            "editor": adapter.editor_selectors,
            "send": adapter.send_selectors,
            "response": adapter.response_selectors,
            "responseText": adapter.response_text_selectors,
            "responseChrome": adapter.response_chrome_selectors,
            "busy": adapter.busy_selectors,
            "responseBusy": adapter.response_busy_selectors,
            "tag": TAG_ATTR,
        });
        Self {
            helpers: HELPERS_JS.replace("__SELECTORS__", &js_literal(&table)),
        }
    }

    fn build(&self, template: &str) -> String {
        template.replace("__HELPERS__", &self.helpers)
    }

    fn state(&self, base: Option<&[u64]>) -> String {
        let base = match base {
            Some(counts) => js_literal(&serde_json::json!(counts)),
            None => "null".to_owned(),
        };
        self.build(STATE_JS).replace("__BASE__", &base)
    }

    fn insert(&self, mode: &str, pieces: &[Option<String>]) -> String {
        // Pieces go in last so prompt text is never scanned for placeholders.
        self.build(INSERT_JS)
            .replace("__MODE__", &js_literal(&serde_json::json!(mode)))
            .replace("__PIECES__", &js_literal(&serde_json::json!(pieces)))
    }
}

/// JSON is a JS expression once U+2028 and U+2029 are escaped.
// Fill the adapter's upload input with the files, as a file chooser would.
const ATTACH_JS: &str = r#"(function () {
  var selectors = __SELECTORS__;
  for (var i = 0; i < selectors.length; i++) {
    var input = document.querySelector(selectors[i]);
    if (input) return { found: true, count: __chuzzSetInputFiles(input, __FILES__) };
  }
  return { found: false, count: 0 };
})()"#;

// Whether every attachment shows on the page by the label the site gives it
// (the plugin's `attachment_label` hook).
const ATTACHED_JS: &str = r#"(function () {
  var text = String(document.body.innerText || document.body.textContent || '');
  var names = __NAMES__;
  for (var i = 0; i < names.length; i++) {
    if (text.indexOf(names[i]) < 0) return false;
  }
  return true;
})()"#;

#[derive(Deserialize)]
struct AttachResult {
    found: bool,
    count: usize,
}

/// A media type from the file extension; the site sniffs the rest.
fn media_type(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("txt" | "text" | "log") => "text/plain",
        Some("md" | "markdown") => "text/markdown",
        Some("csv") => "text/csv",
        Some("json") => "application/json",
        Some("html" | "htm") => "text/html",
        Some("rs") => "text/x-rust",
        Some("py") => "text/x-python",
        Some("js" | "mjs") => "text/javascript",
        Some("ts") => "text/x-typescript",
        Some("c" | "h") => "text/x-c",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Attach local files through the site's upload input and wait until the
/// composer shows each by name.
async fn attach_files(
    client: &mut Client,
    adapter: &SiteAdapter,
    paths: &[std::path::PathBuf],
    timeout: Duration,
) -> Result<(), CliError> {
    use base64::Engine as _;
    let mut entries = Vec::with_capacity(paths.len());
    let mut names = Vec::with_capacity(paths.len());
    for path in paths {
        let bytes = std::fs::read(path).map_err(|error| {
            CliError::usage(format!("cannot read attachment {}: {error}", path.display()))
        })?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| CliError::usage(format!("attachment {} has no file name", path.display())))?
            .to_owned();
        entries.push(serde_json::json!({
            "name": name,
            "type": media_type(path),
            "base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
        }));
        names.push(name);
    }
    let script = ATTACH_JS
        .replace("__SELECTORS__", &js_literal(&serde_json::json!(adapter.upload_input_selectors)))
        .replace("__FILES__", &js_literal(&serde_json::Value::Array(entries)));
    let result: AttachResult = eval_as(client, script, timeout, "attaching files").await?;
    if !result.found {
        return Err(CliError::runtime(format!(
            "the page shows no file upload input ({})",
            adapter.upload_input_selectors.join(", ")
        )));
    }
    eprintln!("chuzz-agent: attached {} file(s): {}", result.count, names.join(", "));
    let labels: Vec<String> = names.iter().map(|name| adapter.hooks.attachment_label(name)).collect();
    let shown = ATTACHED_JS.replace("__NAMES__", &js_literal(&serde_json::json!(labels)));
    let ready_by = Instant::now() + UPLOAD_READY_WAIT;
    loop {
        let visible: bool =
            eval_as(client, shown.clone(), timeout, "reading the attachment chips").await?;
        if visible {
            return Ok(());
        }
        if Instant::now() >= ready_by {
            return Err(CliError::runtime(format!(
                "the composer did not show the attachment(s) within {} s",
                UPLOAD_READY_WAIT.as_secs()
            )));
        }
        nagoya::sleep(SEND_POLL_INTERVAL).await;
    }
}

fn js_literal(value: &serde_json::Value) -> String {
    value
        .to_string()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

pub(super) async fn run_ask(
    reactor_handle: &nagoya::reactor::Handle,
    profile_dir: &std::path::Path,
    adapter: &'static SiteAdapter,
    invocation: &CliInvocation,
    ask: &AskCommand,
    prompt: &str,
) -> Result<i32, CliError> {
    let timeout = invocation.timeout;
    let mut attached = session::ensure_session(
        reactor_handle,
        profile_dir,
        adapter,
        invocation.headless_bin.as_deref(),
        adapter.url,
        timeout,
    )
    .await?;
    let client = &mut attached.client;
    session::wait_for_idle(client, timeout).await?;
    let mut probe = probe_settled(client, adapter, timeout).await?;

    // Precondition: on the site (or its sign-in host, which means signed out).
    let site_host = host_of(adapter.url).unwrap_or_default();
    let page_host = host_of(&probe.href).unwrap_or_default();
    let on_sign_in_host = adapter
        .signed_out_hosts
        .iter()
        .any(|host| page_host.eq_ignore_ascii_case(host));
    if page_host != site_host && !on_sign_in_host {
        eprintln!("chuzz-agent: page is not on {site_host}; loading {}", adapter.url);
        session::navigate(client, adapter.url, timeout).await?;
        session::wait_for_idle(client, timeout).await?;
        probe = probe_settled(client, adapter, timeout).await?;
    }
    // Only positive evidence counts: signed out and unknown both stop here.
    let auth = classify_auth(adapter, &probe);
    if auth.state != AuthState::SignedIn {
        eprintln!(
            "chuzz-agent: not signed in to {} in profile {} (auth {}: {}); run `chuzz-agent {} login` first",
            adapter.name,
            profile_dir.display(),
            auth.state.as_str(),
            auth.reason,
            adapter.name
        );
        return Ok(EXIT_NOT_SIGNED_IN);
    }

    let scripts = Scripts::new(adapter);
    let started = Instant::now();
    let deadline = started + ask.response_timeout;

    // A reply still streaming from an earlier ask would be mistaken for ours.
    let mut state: PageState =
        eval_as(client, scripts.state(None), timeout, "reading reply state").await?;
    while state.busy {
        if Instant::now() >= deadline {
            return Err(CliError::timeout(format!(
                "an earlier reply was still being generated after {} s",
                ask.response_timeout.as_secs()
            )));
        }
        nagoya::sleep(POLL_INTERVAL).await;
        state = eval_as(client, scripts.state(None), timeout, "reading reply state").await?;
    }
    let mut baseline = state.counts;

    if let Some(mode) = &ask.mode {
        select_mode(client, adapter, mode, timeout).await?;
        // Selecting a mode may have opened a new chat: count replies again.
        let fresh: PageState =
            eval_as(client, scripts.state(None), timeout, "reading reply state").await?;
        baseline = fresh.counts;
    }
    if !ask.attachments.is_empty() {
        attach_files(client, adapter, &ask.attachments, timeout).await?;
    }

    let text = normalize_prompt(prompt);
    insert_prompt(client, &scripts, adapter, &text, timeout).await?;
    let ready_wait = if ask.attachments.is_empty() { SEND_READY_WAIT } else { UPLOAD_READY_WAIT };
    send_prompt(client, &scripts, adapter, &baseline, ready_wait, timeout).await?;
    eprintln!("chuzz-agent: prompt sent; waiting for the reply");

    let mut out = Output::new(ask.output, ask.stream);
    let result = await_reply(
        adapter,
        client,
        &scripts,
        &baseline,
        deadline,
        ask.response_timeout,
        timeout,
        &mut out,
    )
    .await;
    match result {
        Ok((reply, href)) => {
            out.finish(adapter.name, &reply, &href, started.elapsed())?;
            Ok(EXIT_OK)
        }
        Err(error) => {
            out.abort();
            Err(error)
        }
    }
}

fn host_of(href: &str) -> Option<String> {
    url::Url::parse(href)
        .ok()?
        .host_str()
        .map(str::to_ascii_lowercase)
}

/// Unix line endings, outer whitespace trimmed. Inner newlines stay.
fn normalize_prompt(prompt: &str) -> String {
    prompt
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned()
}

/// Text with every whitespace and zero-width character removed; matches the
/// page's `squeeze`, so editor content compares equal however it is wrapped.
fn squeeze(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '\u{200b}' | '\u{feff}'))
        .collect()
}

async fn eval_as<T: DeserializeOwned>(
    client: &mut Client,
    script: String,
    timeout: Duration,
    what: &str,
) -> Result<T, CliError> {
    let value = session::evaluate(client, script, timeout).await?;
    // The decode error can quote page text, so it is not passed on.
    serde_json::from_value(value)
        .map_err(|_| CliError::runtime(format!("{what}: the page answered in an unexpected shape")))
}

async fn editor_text(
    client: &mut Client,
    scripts: &Scripts,
    timeout: Duration,
) -> Result<String, CliError> {
    let script = scripts.build(EDITOR_TEXT_JS);
    let answer: EditorText = eval_as(client, script, timeout, "reading the prompt editor").await?;
    if !answer.found {
        return Err(CliError::runtime("the prompt editor disappeared while typing"));
    }
    Ok(answer.text)
}

async fn clear_editor(
    client: &mut Client,
    scripts: &Scripts,
    timeout: Duration,
) -> Result<(), CliError> {
    session::evaluate(client, scripts.build(CLEAR_EDITOR_JS), timeout).await?;
    Ok(())
}

fn tagged_node<'a>(nodes: &'a [SemanticNode], name: &str) -> Option<&'a SemanticNode> {
    nodes
        .iter()
        .find(|node| node.attributes.get(TAG_ATTR).map(String::as_str) == Some(name))
}

/// Give the editor engine focus so key input goes to it. Page focus from the
/// tag script stays as the fallback.
async fn focus_editor(client: &mut Client, timeout: Duration) -> Result<(), CliError> {
    let snapshot = match session::inspect(client, timeout).await {
        Ok(snapshot) => snapshot,
        Err(error) => {
            eprintln!("chuzz-agent: {}; using page focus", error.message);
            return Ok(());
        }
    };
    let node = tagged_node(&snapshot.nodes, "editor").or_else(|| {
        snapshot
            .nodes
            .iter()
            .find(|node| node.role.eq_ignore_ascii_case("textbox") && node.visible && node.enabled)
    });
    let Some(node) = node else {
        eprintln!("chuzz-agent: prompt editor is not in the semantic tree; using page focus");
        return Ok(());
    };
    let focus = AgentAction::Focus { node_id: node.id };
    if let Err(error) = session::act(client, focus, timeout).await {
        eprintln!(
            "chuzz-agent: engine focus on the prompt editor failed ({}); using page focus",
            error.message
        );
    }
    Ok(())
}

async fn press_key(
    client: &mut Client,
    key: &str,
    code: &str,
    modifiers: Modifiers,
    timeout: Duration,
) -> Result<(), CliError> {
    for phase in [KeyPhase::Down, KeyPhase::Up] {
        let input = InputCommand::Key {
            phase,
            key: key.to_owned(),
            code: code.to_owned(),
            modifiers,
        };
        session::act(client, AgentAction::Input(input), timeout).await?;
    }
    Ok(())
}

/// One character through engine key input. A newline is Shift+Enter, the
/// line break that does not send.
async fn press_char(client: &mut Client, c: char, timeout: Duration) -> Result<(), CliError> {
    if c == '\n' {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        return press_key(client, "Enter", "Enter", shift, timeout).await;
    }
    let code = match c {
        'a'..='z' | 'A'..='Z' => format!("Key{}", c.to_ascii_uppercase()),
        '0'..='9' => format!("Digit{c}"),
        ' ' => "Space".to_owned(),
        _ => String::new(),
    };
    let modifiers = Modifiers {
        shift: c.is_ascii_uppercase(),
        ..Modifiers::default()
    };
    press_key(client, &c.to_string(), &code, modifiers, timeout).await
}

/// Put the prompt in the editor and check it landed.
///
/// Short prompts go through engine key input when the first key shows up in
/// the editor. Otherwise (long prompts, or no contenteditable text insertion
/// in the engine) the text goes in chunks through page text insertion.
async fn insert_prompt(
    client: &mut Client,
    scripts: &Scripts,
    adapter: &SiteAdapter,
    prompt: &str,
    timeout: Duration,
) -> Result<(), CliError> {
    let tag: EditorTag =
        eval_as(client, scripts.build(TAG_EDITOR_JS), timeout, "finding the prompt editor").await?;
    if !tag.found {
        return Err(CliError::runtime(format!(
            "no prompt editor matched the {} adapter's editor selectors; run `chuzz-agent {} status` to see the page state",
            adapter.name, adapter.name
        )));
    }
    if tag.chars > 0 {
        eprintln!("chuzz-agent: clearing a draft left in the prompt editor");
        clear_editor(client, scripts, timeout).await?;
    }
    focus_editor(client, timeout).await?;

    let expected = squeeze(prompt);
    let char_count = prompt.chars().count();
    let keyable = char_count <= KEY_PATH_MAX_CHARS
        && prompt.chars().all(|c| c == '\n' || !c.is_control());

    if keyable && let Some(first) = prompt.chars().next() {
        press_char(client, first, timeout).await?;
        let after_first = editor_text(client, scripts, timeout).await?;
        if after_first == squeeze(&first.to_string()) {
            for c in prompt.chars().skip(1) {
                press_char(client, c, timeout).await?;
            }
            if editor_text(client, scripts, timeout).await? == expected {
                eprintln!("chuzz-agent: typed the prompt ({char_count} chars) with key input");
                return Ok(());
            }
            eprintln!(
                "chuzz-agent: key input did not reproduce the prompt; retyping with page text insertion"
            );
            clear_editor(client, scripts, timeout).await?;
        } else if !after_first.is_empty() {
            clear_editor(client, scripts, timeout).await?;
        }
    }

    insert_with_page_text(client, scripts, prompt, timeout).await?;
    let landed = editor_text(client, scripts, timeout).await?;
    if landed != expected {
        return Err(CliError::runtime(format!(
            "the prompt did not land in the editor: it holds {} of {} expected non-space characters",
            landed.chars().count(),
            expected.chars().count()
        )));
    }
    Ok(())
}

async fn insert_with_page_text(
    client: &mut Client,
    scripts: &Scripts,
    prompt: &str,
    timeout: Duration,
) -> Result<(), CliError> {
    let chunks = chunk_pieces(prompt_pieces(prompt));
    let mut mode = "auto".to_owned();
    for chunk in &chunks {
        let result: InsertResult = eval_as(
            client,
            scripts.insert(&mode, chunk),
            timeout,
            "inserting prompt text",
        )
        .await?;
        if !result.ok {
            return Err(CliError::runtime(format!(
                "page text insertion ({}) stopped partway through the prompt",
                result.how
            )));
        }
        if mode == "auto" {
            eprintln!(
                "chuzz-agent: inserting the prompt ({} chars, {} chunk(s)) with page text insertion ({})",
                prompt.chars().count(),
                chunks.len(),
                result.how
            );
            mode = result.how;
        }
    }
    Ok(())
}

/// Text runs of at most `CHUNK_MAX_BYTES`, with `None` for each line break.
fn prompt_pieces(prompt: &str) -> Vec<Option<String>> {
    let mut pieces = Vec::new();
    for (index, line) in prompt.split('\n').enumerate() {
        if index > 0 {
            pieces.push(None);
        }
        let mut rest = line;
        while !rest.is_empty() {
            let mut cut = rest.len().min(CHUNK_MAX_BYTES);
            while !rest.is_char_boundary(cut) {
                cut -= 1;
            }
            pieces.push(Some(rest[..cut].to_owned()));
            rest = &rest[cut..];
        }
    }
    pieces
}

/// Group pieces into page calls of about `CHUNK_MAX_BYTES` each.
fn chunk_pieces(pieces: Vec<Option<String>>) -> Vec<Vec<Option<String>>> {
    let mut chunks: Vec<Vec<Option<String>>> = Vec::new();
    let mut current: Vec<Option<String>> = Vec::new();
    let mut bytes = 0usize;
    for piece in pieces {
        let size = piece.as_ref().map_or(1, String::len);
        if !current.is_empty() && bytes + size > CHUNK_MAX_BYTES {
            chunks.push(std::mem::take(&mut current));
            bytes = 0;
        }
        bytes += size;
        current.push(piece);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

// Whether the visible control named __NAME__ reports itself selected:
// true/false from aria-selected, aria-pressed or aria-checked, null when it
// carries none of them.
const MODE_STATE_JS: &str = r#"(function () {
  var want = __NAME__.toLowerCase();
  var list = document.querySelectorAll('button, [role="tab"], [role="radio"], [role="option"]');
  for (var i = 0; i < list.length; i++) {
    var el = list[i];
    var name = String(el.getAttribute('aria-label') || el.textContent || '').trim().toLowerCase();
    if (name !== want) continue;
    var r = el.getBoundingClientRect();
    if (!r.width && !r.height) continue;
    var attrs = ['aria-selected', 'aria-pressed', 'aria-checked'];
    for (var k = 0; k < attrs.length; k++) {
      var v = el.getAttribute(attrs[k]);
      if (v === 'true') return true;
      if (v === 'false') return false;
    }
    return null;
  }
  return null;
})()"#;

/// Switch the composer to `mode` by clicking its toggle in the semantic tree.
/// The name must be one of the adapter's modes, and the toggle must be on the
/// page: a mode the account is not offered stops here, naming what is shown.
// Click the app's New chat control; reports whether one was found.
const NEW_CHAT_JS: &str = r#"(function () {
  var selectors = __SELECTORS__;
  for (var i = 0; i < selectors.length; i++) {
    var link = document.querySelector(selectors[i]);
    if (link) { link.click(); return true; }
  }
  return false;
})()"#;

/// Whether the page shows a conversation rather than the site's new-chat page.
pub(super) async fn in_conversation(
    client: &mut Client,
    adapter: &SiteAdapter,
    timeout: Duration,
) -> Result<bool, CliError> {
    let href: String =
        eval_as(client, "String(location.href || '')".to_owned(), timeout, "reading the page address").await?;
    Ok(!adapter.hooks.is_new_chat_page(adapter, &href))
}

// Click a dialog button confirming the new chat, if one is showing.
const NEW_CHAT_CONFIRM_JS: &str = r#"(function () {
  var selectors = __SELECTORS__, names = __NAMES__;
  for (var i = 0; i < selectors.length; i++) {
    var buttons = document.querySelectorAll(selectors[i]);
    for (var j = 0; j < buttons.length; j++) {
      var text = String(buttons[j].textContent || '').replace(/\s+/g, ' ').trim();
      if (names.indexOf(text) >= 0) { buttons[j].click(); return true; }
    }
  }
  return false;
})()"#;

/// How long the app gets to switch to a new chat after its control is clicked.
const NEW_CHAT_WAIT: Duration = Duration::from_secs(5);

/// Open a new chat in the page through the app's own control (its router, no
/// reload), confirming the app's prompt if it asks, or by navigating when the
/// page has no such control or does not switch.
pub(super) async fn open_new_chat(
    client: &mut Client,
    adapter: &SiteAdapter,
    timeout: Duration,
) -> Result<(), CliError> {
    let script = NEW_CHAT_JS
        .replace("__SELECTORS__", &js_literal(&serde_json::json!(adapter.new_chat_selectors)));
    let clicked: bool = eval_as(client, script, timeout, "opening a new chat").await?;
    let mut switched = false;
    if clicked {
        let confirm = NEW_CHAT_CONFIRM_JS
            .replace("__SELECTORS__", &js_literal(&serde_json::json!(adapter.new_chat_confirm_selectors)))
            .replace("__NAMES__", &js_literal(&serde_json::json!(adapter.new_chat_confirm_names)));
        let give_up = Instant::now() + NEW_CHAT_WAIT;
        loop {
            if !in_conversation(client, adapter, timeout).await? {
                switched = true;
                break;
            }
            if Instant::now() >= give_up {
                break;
            }
            let _: bool = eval_as(client, confirm.clone(), timeout, "confirming the new chat").await?;
            nagoya::sleep(SEND_POLL_INTERVAL).await;
        }
    }
    if switched {
        eprintln!("chuzz-agent: opened a new chat");
    } else {
        eprintln!("chuzz-agent: the page did not open a new chat in place; navigating to one");
        session::navigate(client, adapter.url, timeout).await?;
    }
    session::wait_for_idle(client, timeout).await
}

async fn select_mode(
    client: &mut Client,
    adapter: &SiteAdapter,
    mode: &str,
    timeout: Duration,
) -> Result<(), CliError> {
    let Some(name) = adapter
        .mode_names
        .iter()
        .find(|candidate| candidate.eq_ignore_ascii_case(mode))
    else {
        return Err(CliError::usage(format!(
            "unknown mode '{mode}' for {}; known modes: {}",
            adapter.name,
            adapter.mode_names.join(", ")
        )));
    };
    // The app renders its toggles after the editor; give it a moment. A
    // conversation shows none: open a new chat at once, in the page (its own
    // New chat control, no reload) or, failing that, by navigating.
    let is_toggle = |node: &&SemanticNode, wanted: &str| {
        node.visible && node.enabled && node.name.trim().eq_ignore_ascii_case(wanted)
    };
    let mut snapshot = session::inspect(client, timeout).await?;
    let has_toggle =
        |snapshot: &AgentSnapshot| snapshot.nodes.iter().any(|node| is_toggle(&node, name));
    if !has_toggle(&snapshot) && in_conversation(client, adapter, timeout).await? {
        open_new_chat(client, adapter, timeout).await?;
        snapshot = session::inspect(client, timeout).await?;
    }
    let mut ready_by = Instant::now() + MODE_READY_WAIT;
    let mut navigated = false;
    while !has_toggle(&snapshot) {
        if Instant::now() >= ready_by {
            if navigated {
                break;
            }
            navigated = true;
            eprintln!("chuzz-agent: no mode toggles after opening a new chat; reloading it");
            session::navigate(client, adapter.url, timeout).await?;
            session::wait_for_idle(client, timeout).await?;
            ready_by = Instant::now() + MODE_READY_WAIT;
        } else {
            nagoya::sleep(SEND_POLL_INTERVAL).await;
        }
        snapshot = session::inspect(client, timeout).await?;
    }
    let Some(node) = snapshot.nodes.iter().find(|node| is_toggle(node, name)) else {
        let shown: Vec<&str> = adapter
            .mode_names
            .iter()
            .copied()
            .filter(|other| snapshot.nodes.iter().any(|node| is_toggle(&node, other)))
            .collect();
        return Err(CliError::runtime(format!(
            "the page shows no '{name}' mode toggle (shown: {})",
            if shown.is_empty() { "none".to_owned() } else { shown.join(", ") }
        )));
    };
    let script = MODE_STATE_JS.replace("__NAME__", &js_literal(&serde_json::json!(name)));
    let before: Option<bool> =
        eval_as(client, script.clone(), timeout, "reading the mode toggle").await?;
    if before == Some(true) {
        eprintln!("chuzz-agent: composer already in {name} mode");
        return Ok(());
    }
    session::act(client, AgentAction::Click { node_id: node.id }, timeout).await?;
    session::wait_for_idle(client, timeout).await?;
    let after: Option<bool> =
        eval_as(client, script, timeout, "reading the mode toggle").await?;
    match after {
        Some(false) => Err(CliError::runtime(format!(
            "clicked the {name} mode toggle but it did not become selected"
        ))),
        Some(true) => {
            eprintln!("chuzz-agent: switched the composer to {name} mode");
            Ok(())
        }
        None => {
            eprintln!("chuzz-agent: clicked the {name} mode toggle (it reports no selected state)");
            Ok(())
        }
    }
}

fn is_send_button(node: &SemanticNode, adapter: &SiteAdapter) -> bool {
    node.role.eq_ignore_ascii_case("button")
        && node.enabled
        && node.visible
        && adapter
            .send_names
            .iter()
            .any(|name| node.name.trim().eq_ignore_ascii_case(name))
}

/// Click the enabled send button, else press Enter in the editor; then make
/// sure the send took (new reply, busy indicator, or emptied editor).
async fn send_prompt(
    client: &mut Client,
    scripts: &Scripts,
    adapter: &SiteAdapter,
    baseline: &[u64],
    ready_wait: Duration,
    timeout: Duration,
) -> Result<(), CliError> {
    // The button enables once the app has seen the text.
    let ready_by = Instant::now() + ready_wait;
    let what = "finding the send button";
    let mut tag: SendTag = eval_as(client, scripts.build(TAG_SEND_JS), timeout, what).await?;
    while !tag.enabled && Instant::now() < ready_by {
        nagoya::sleep(SEND_POLL_INTERVAL).await;
        tag = eval_as(client, scripts.build(TAG_SEND_JS), timeout, what).await?;
    }

    let mut clicked = false;
    if tag.enabled {
        let nodes = match session::inspect(client, timeout).await {
            Ok(snapshot) => snapshot.nodes,
            Err(error) => {
                eprintln!("chuzz-agent: {}", error.message);
                Vec::new()
            }
        };
        let node = tagged_node(&nodes, "send")
            .or_else(|| nodes.iter().find(|node| is_send_button(node, adapter)));
        if let Some(node) = node {
            let click = AgentAction::Click { node_id: node.id };
            match session::act(client, click, timeout).await {
                Ok(()) => clicked = true,
                Err(error) => eprintln!("chuzz-agent: send click failed ({})", error.message),
            }
        }
    }
    if !clicked {
        eprintln!(
            "chuzz-agent: {}; pressing Enter in the editor",
            if tag.found {
                "send button is not clickable"
            } else {
                "no send button found"
            }
        );
        focus_editor(client, timeout).await?;
        press_key(client, "Enter", "Enter", Modifiers::default(), timeout).await?;
    }
    if send_took(client, scripts, baseline, timeout).await? {
        return Ok(());
    }
    if clicked {
        eprintln!("chuzz-agent: the send click had no effect; pressing Enter in the editor");
        focus_editor(client, timeout).await?;
        press_key(client, "Enter", "Enter", Modifiers::default(), timeout).await?;
        if send_took(client, scripts, baseline, timeout).await? {
            return Ok(());
        }
    }
    Err(CliError::runtime(
        "the prompt was not sent: no reply appeared, nothing went busy and the editor kept its text",
    ))
}

async fn send_took(
    client: &mut Client,
    scripts: &Scripts,
    baseline: &[u64],
    timeout: Duration,
) -> Result<bool, CliError> {
    let give_up = Instant::now() + SEND_ACK_WAIT;
    loop {
        let state: PageState =
            eval_as(client, scripts.state(Some(baseline)), timeout, "reading reply state").await?;
        if state.fresh || state.busy || state.editor_chars == 0 {
            return Ok(true);
        }
        if Instant::now() >= give_up {
            return Ok(false);
        }
        nagoya::sleep(SEND_POLL_INTERVAL).await;
    }
}

/// Poll until the new reply exists, nothing is busy, and its text is
/// non-empty and equal across two polls `POLL_INTERVAL` apart.
async fn await_reply(
    adapter: &SiteAdapter,
    client: &mut Client,
    scripts: &Scripts,
    baseline: &[u64],
    deadline: Instant,
    limit: Duration,
    timeout: Duration,
    out: &mut Output,
) -> Result<(String, String), CliError> {
    let mut previous: Option<String> = None;
    let mut empty_idle = 0u32;
    loop {
        if Instant::now() >= deadline {
            return Err(CliError::timeout(format!(
                "no complete reply within {} s (raise --timeout-secs)",
                limit.as_secs()
            )));
        }
        let state: PageState =
            eval_as(client, scripts.state(Some(baseline)), timeout, "reading reply state").await?;
        if state.fresh {
            let text = adapter.hooks.clean_reply(state.text.trim().to_owned());
            out.progress(&text)?;
            if state.busy {
                empty_idle = 0;
            } else if text.is_empty() {
                empty_idle += 1;
                if empty_idle >= EMPTY_IDLE_POLLS {
                    return Err(CliError::extraction(
                        "the reply finished but its text is empty; the adapter's response text selectors may be stale",
                    ));
                }
            } else if previous.as_deref() == Some(text.as_str()) {
                return Ok((text, state.href));
            }
            previous = Some(text);
        }
        nagoya::sleep(POLL_INTERVAL).await;
    }
}

fn write_stdout(text: &str) -> Result<(), CliError> {
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|error| CliError::runtime(format!("writing to stdout: {error}")))
}

/// stdout for `ask`: the reply only. With `--stream` the text appears as it
/// grows; JSON mode streams `{"delta": ...}` lines before the final object.
struct Output {
    mode: OutputMode,
    stream: bool,
    printed: String,
    diverged: bool,
}

impl Output {
    fn new(mode: OutputMode, stream: bool) -> Self {
        Self {
            mode,
            stream,
            printed: String::new(),
            diverged: false,
        }
    }

    fn emit_delta(&mut self, delta: &str) -> Result<(), CliError> {
        if delta.is_empty() {
            return Ok(());
        }
        match self.mode {
            OutputMode::Text => write_stdout(delta)?,
            OutputMode::Json => {
                write_stdout(&format!("{}\n", serde_json::json!({ "delta": delta })))?;
            }
        }
        self.printed.push_str(delta);
        Ok(())
    }

    /// Print only appended text. A rewrite stops streaming until completion.
    fn progress(&mut self, text: &str) -> Result<(), CliError> {
        if !self.stream || self.diverged {
            return Ok(());
        }
        if !text.starts_with(self.printed.as_str()) {
            self.diverged = true;
            eprintln!(
                "chuzz-agent: the reply was rewritten while streaming; the rest prints when it completes"
            );
            return Ok(());
        }
        let delta = text[self.printed.len()..].to_owned();
        self.emit_delta(&delta)
    }

    fn finish(
        &mut self,
        site: &str,
        reply: &str,
        href: &str,
        elapsed: Duration,
    ) -> Result<(), CliError> {
        let prefix_ok = reply.starts_with(self.printed.as_str());
        if self.stream && prefix_ok {
            let rest = reply[self.printed.len()..].to_owned();
            self.emit_delta(&rest)?;
        }
        match self.mode {
            OutputMode::Text => {
                if !self.stream {
                    write_stdout(reply)?;
                } else if !prefix_ok {
                    // Streamed text is not a prefix of the final reply.
                    eprintln!(
                        "chuzz-agent: the streamed text differs from the final reply; printing it in full"
                    );
                    write_stdout("\n")?;
                    write_stdout(reply)?;
                }
                write_stdout("\n")
            }
            OutputMode::Json => {
                let object = serde_json::json!({
                    "site": site,
                    "response": reply,
                    "href": href,
                    "elapsedMs": u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
                });
                write_stdout(&format!("{object}\n"))
            }
        }
    }

    /// End a partly streamed text line so the error does not run into it.
    fn abort(&self) {
        if self.stream && self.mode == OutputMode::Text && !self.printed.is_empty() {
            let _ = write_stdout("\n");
        }
    }
}
