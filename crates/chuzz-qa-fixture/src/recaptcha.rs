//! Offline reCAPTCHA Enterprise fixture for `google.com/sorry`.
//!
//! Google's files are never in this repository. `--recaptcha-dir DIR` names a
//! directory holding a saved release (`recaptcha__en.js`, `anchor/anchor.html`,
//! `anchor/styles.css`); without it every route here is absent. The browser
//! reaches these routes under their real host names through
//! `CHUZZ_CONNECT_TO`, so the origins, `Sec-Fetch-*` and cookies are the ones
//! the live site sees. Only the sorry page shell and the RPC answers are ours.

use std::path::Path;
use std::sync::{Mutex, OnceLock};

const SORRY_HTML: &str = include_str!("../../../apps/chuzz/src/platform/qa/recaptcha-sorry.html");

/// A fixed 9x9 PNG standing in for every challenge tile payload.
const PNG_9X9: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 9, 0, 0, 0, 9, 8, 6, 0,
    0, 0, 224, 145, 6, 16, 0, 0, 0, 20, 73, 68, 65, 84, 120, 156, 99, 112, 233, 56, 243, 159, 16,
    102, 24, 85, 68, 148, 34, 0, 21, 176, 209, 200, 135, 62, 237, 65, 0, 0, 0, 0, 73, 69, 78, 68,
    174, 66, 96, 130,
];

const RELOAD_ANSWER: &[u8] = b")]}'\n[\"rresp\",\"03AFcWeA-c-multicaptcha\",120,null,[\"pmeta\",null,[\"/m/0k4j\",null,null,3,3]],\"dynamic\"]";
const USERVERIFY_ANSWER: &[u8] = b")]}'\n[\"uvresp\",\"03AFcWeA-fixture-token\",null,120]";

struct Release {
    bundle: Vec<u8>,
    anchor: Vec<u8>,
    styles: Vec<u8>,
    bframe: Vec<u8>,
    worker: Vec<u8>,
    sorry: Vec<u8>,
}

static RELEASE: OnceLock<Release> = OnceLock::new();

#[derive(Default)]
struct Seen {
    bundle_fetches: usize,
    worker_fetches: usize,
    reload: Option<String>,
    userverify: usize,
    submitted: Option<String>,
}

static SEEN: Mutex<Seen> = Mutex::new(Seen {
    bundle_fetches: 0,
    worker_fetches: 0,
    reload: None,
    userverify: 0,
    submitted: None,
});

fn between<'a>(text: &'a str, needle: &str, quote: char) -> Result<&'a str, String> {
    let start = text
        .find(needle)
        .ok_or_else(|| format!("anchor.html has no `{needle}`"))?
        + needle.len();
    let rest = &text[start..];
    let end = rest
        .find(quote)
        .ok_or_else(|| format!("anchor.html `{needle}` is unterminated"))?;
    Ok(&rest[..end])
}

/// The `["conf",...]` array the anchor frame was rendered with, which the
/// bframe needs too. It is written with `\x22` escapes inside a JS string.
fn conf_array(anchor: &str) -> Result<&str, String> {
    let start = anchor
        .find("[\\x22conf\\x22,")
        .ok_or("anchor.html has no conf array")?;
    let bytes = anchor.as_bytes();
    let (mut index, mut depth, mut in_string) = (start, 0usize, false);
    while index < bytes.len() {
        if bytes[index..].starts_with(b"\\x22") {
            in_string = !in_string;
            index += 4;
            continue;
        }
        if !in_string {
            match bytes[index] {
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(&anchor[start..=index]);
                    }
                }
                _ => {}
            }
        }
        index += 1;
    }
    Err("anchor.html conf array is unterminated".to_owned())
}

/// Loads a saved release. Called once at startup when `--recaptcha-dir` is given.
pub fn load(dir: &Path) -> Result<(), String> {
    let read = |name: &str| {
        std::fs::read(dir.join(name))
            .map_err(|error| format!("{}: {error}", dir.join(name).display()))
    };
    let bundle = read("recaptcha__en.js")?;
    let anchor = read("anchor/anchor.html")?;
    let styles = read("anchor/styles.css")?;
    let anchor_text = std::str::from_utf8(&anchor).map_err(|error| error.to_string())?;
    let api_base = between(anchor_text, "window['__recaptcha_api'] = '", '\'')?;
    let script_src = between(anchor_text, "script type=\"text/javascript\" src=\"", '"')?;
    let css_href = between(anchor_text, "stylesheet\" type=\"text/css\" href=\"", '"')?;
    let conf = conf_array(anchor_text)?;
    let bframe = format!(
        "<!DOCTYPE HTML><html dir=\"ltr\" lang=\"en\"><head>\
         <meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\">\
         <link rel=\"stylesheet\" type=\"text/css\" href=\"{css_href}\">\
         <script type=\"text/javascript\">window['__recaptcha_api'] = '{api_base}';</script>\
         <script type=\"text/javascript\" src=\"{script_src}\"></script>\
         </head><body><input type=\"hidden\" id=\"recaptcha-token\" value=\"03AFcWeA-bframe-init\">\
         <script type=\"text/javascript\">recaptcha.frame.Main.init(\"[\\x22finput\\x22,null,{conf}]\");</script>\
         </body></html>"
    )
    .into_bytes();
    let worker = format!("importScripts('{script_src}');").into_bytes();
    let sorry = SORRY_HTML
        .replace("{{API_BASE}}", api_base)
        .replace("{{SCRIPT_SRC}}", script_src)
        .into_bytes();
    RELEASE
        .set(Release {
            bundle,
            anchor,
            styles,
            bframe,
            worker,
            sorry,
        })
        .map_err(|_| "reCAPTCHA release already loaded".to_owned())
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The answer for a reCAPTCHA route, or `None` when the path is not one (or no
/// release was loaded). `header` reads a lowercase request header.
pub fn route(
    method: &str,
    path: &str,
    header: &dyn Fn(&str) -> String,
    body: &[u8],
) -> Option<(&'static str, &'static str, Vec<u8>)> {
    let release = RELEASE.get()?;
    let path = path.split('?').next().unwrap_or(path);
    let mut seen = SEEN.lock().ok()?;
    let ok = "200 OK";
    Some(if path == "/sorry/index" && method == "POST" {
        let token = String::from_utf8_lossy(body)
            .split('&')
            .find_map(|pair| pair.strip_prefix("g-recaptcha-response="))
            .unwrap_or_default()
            .to_owned();
        seen.submitted = Some(token);
        (
            ok,
            "text/html; charset=utf-8",
            b"<!doctype html><title>Submitted</title><output>READY: RECAPTCHA FORM SUBMITTED</output>"
                .to_vec(),
        )
    } else if path == "/sorry/index" {
        (ok, "text/html; charset=utf-8", release.sorry.clone())
    } else if path == "/recaptcha-qa/state" {
        let reload = seen
            .reload
            .as_deref()
            .map_or("null".to_owned(), str::to_owned);
        let submitted = seen
            .submitted
            .as_deref()
            .map_or("null".to_owned(), json_string);
        let state = format!(
            "{{\"bundle\":{},\"worker\":{},\"reload\":{reload},\"userverify\":{},\"submitted\":{submitted}}}",
            seen.bundle_fetches, seen.worker_fetches, seen.userverify
        );
        (ok, "application/json", state.into_bytes())
    } else if path.ends_with("/recaptcha__en.js") {
        seen.bundle_fetches += 1;
        (ok, "text/javascript; charset=utf-8", release.bundle.clone())
    } else if path.ends_with("/styles__ltr.css") {
        (ok, "text/css; charset=utf-8", release.styles.clone())
    } else if path.starts_with("/recaptcha/") && path.contains("/anchor") {
        (ok, "text/html; charset=utf-8", release.anchor.clone())
    } else if path.starts_with("/recaptcha/") && path.contains("/bframe") {
        (ok, "text/html; charset=utf-8", release.bframe.clone())
    } else if path.starts_with("/recaptcha/") && path.contains("/webworker.js") {
        seen.worker_fetches += 1;
        (ok, "text/javascript; charset=utf-8", release.worker.clone())
    } else if path.starts_with("/recaptcha/") && path.ends_with("/reload") {
        seen.reload = Some(format!(
            "{{\"method\":{},\"origin\":{},\"mode\":{},\"site\":{},\"bytes\":{}}}",
            json_string(method),
            json_string(&header("origin")),
            json_string(&header("sec-fetch-mode")),
            json_string(&header("sec-fetch-site")),
            body.len()
        ));
        (
            ok,
            "application/json; charset=utf-8",
            RELOAD_ANSWER.to_vec(),
        )
    } else if path.starts_with("/recaptcha/") && path.contains("/payload") {
        (ok, "image/png", PNG_9X9.to_vec())
    } else if path.starts_with("/recaptcha/") && path.contains("/userverify") {
        seen.userverify += 1;
        (
            ok,
            "application/json; charset=utf-8",
            USERVERIFY_ANSWER.to_vec(),
        )
    } else if path.starts_with("/s/roboto/") {
        // The release's Roboto from fonts.gstatic.com; the fallback face is fine.
        (
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"no font".to_vec(),
        )
    } else if path.starts_with("/recaptcha/") {
        // Telemetry and the other RPCs the client fires and does not read.
        (ok, "text/plain; charset=utf-8", b"ok".to_vec())
    } else {
        return None;
    })
}
