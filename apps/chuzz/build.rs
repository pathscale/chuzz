#[path = "build_caps.rs"]
mod caps;

use std::process::Command;

// Everything below is the embedded browser chrome, which only a `gui` build
// compiles. Off that feature these are dead, and an unused import is a warning
// the workspace denies.
#[cfg(feature = "gui")]
use std::fs;
#[cfg(feature = "gui")]
use std::io::Write;
#[cfg(feature = "gui")]
use std::path::{Path, PathBuf};

#[cfg(feature = "gui")]
use brotli::CompressorWriter;

#[cfg(feature = "gui")]
const CSS_MARKER: &str = "__CHUZZ_EMBEDDED_CSS__";
#[cfg(feature = "gui")]
const JS_URL: &str = "chuzz://ui/__chuzz__/app.js";

/// First line of a command's stdout, or `None` when it fails or prints nothing.
fn first_line(cmd: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let line = text.lines().next()?.trim().to_string();
    (!line.is_empty()).then_some(line)
}

/// Stamps the binary with which code it is and when it was compiled.
///
/// Ported from AgencyZero's `apps/gui/build.rs`, for the same reason it exists
/// there: `version` alone cannot answer "am I testing the fix?". A version is
/// bumped by hand and a stale bundle looks identical to a fresh one, which
/// already cost a round of testing here when a binary was swapped underneath a
/// running app and the old process kept serving the old code.
///
/// The commit says which code; a trailing `*` says the tree had uncommitted
/// edits on top of it; the timestamp says when, which is what gets compared
/// against "I just rebuilt".
fn stamp_build() {
    let sha =
        first_line("git", &["rev-parse", "--short=9", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let dirty = first_line("git", &["status", "--porcelain"]).is_some();
    println!(
        "cargo:rustc-env=CHUZZ_GIT_SHA={sha}{}",
        if dirty { "*" } else { "" }
    );

    // Local time on purpose: this string is read by a human comparing it to the
    // clock on the same machine that ran the build.
    let built = first_line("date", &["+%Y-%m-%d %H:%M:%S"]).unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=CHUZZ_BUILT_AT={built}");

    // A commit moves HEAD or a ref; a code edit touches `src`. Either has to
    // rerun this script, or the stamp would describe some earlier build.
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/refs");
    println!("cargo:rerun-if-changed=src");
}

#[cfg(feature = "gui")]
fn compress_asset(path: &Path, output: &Path, quality: u32) -> usize {
    let input = caps::read_bytes(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    let mut compressed = CappedWriter {
        file: fs::File::create(output).expect("write embedded Chuzz UI asset"),
        written: 0,
    };
    {
        let mut encoder = CompressorWriter::new(&mut compressed, 4096, quality, 22);
        encoder
            .write_all(&input)
            .unwrap_or_else(|error| panic!("cannot compress {}: {error}", path.display()));
    }
    compressed.flush().expect("write embedded Chuzz UI asset");
    input.len()
}

#[cfg(feature = "gui")]
fn env_flag(name: &str) -> bool {
    println!("cargo:rerun-if-env-changed={name}");
    std::env::var(name)
        .map(|value| {
            let trimmed = value.trim();
            trimmed == "1"
                || trimmed.eq_ignore_ascii_case("true")
                || trimmed.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

#[cfg(feature = "gui")]
fn compress_bytes(input: &[u8], output: &Path, quality: u32) -> usize {
    let mut compressed = CappedWriter {
        file: fs::File::create(output).expect("write embedded Chuzz UI asset"),
        written: 0,
    };
    {
        let mut encoder = CompressorWriter::new(&mut compressed, 4096, quality, 22);
        encoder
            .write_all(input)
            .expect("compress embedded Chuzz UI asset");
    }
    compressed.flush().expect("write embedded Chuzz UI asset");
    input.len()
}

#[cfg(feature = "gui")]
fn write_embedded_module(out_dir: &Path, css_len: usize, js_len: usize) {
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"dark light\"><title>Chuzz</title><style>{CSS_MARKER}</style></head><body><div id=\"root\"></div><script>globalThis.__CHUZZ_BLITZ__=true</script><script src=\"{JS_URL}\"></script></body></html>"
    );
    let generated = format!(
        "const CHUZZ_SHELL_HTML: &str = {html:?};\n\
         const CHUZZ_CSS_MARKER: &str = {CSS_MARKER:?};\n\
         const CHUZZ_JS_URL: &str = {JS_URL:?};\n\
         const CHUZZ_CSS_LEN: usize = {css_len};\n\
         const CHUZZ_JS_LEN: usize = {js_len};\n\
         const CHUZZ_CSS_BROTLI: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/embedded.css.br\"));\n\
         const CHUZZ_JS_BROTLI: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/embedded.js.br\"));\n"
    );
    fs::write(out_dir.join("chuzz_embedded.rs"), generated)
        .expect("write embedded Chuzz UI module");
}

#[cfg(feature = "gui")]
fn write_placeholder_frontend(out_dir: &Path, quality: u32) {
    const PLACEHOLDER_CSS: &[u8] = b"html,body,#root{margin:0;width:100%;height:100%;background:#0c0e13;color:#e5e7eb;font-family:sans-serif;}";
    const PLACEHOLDER_JS: &[u8] = b"(function(){var r=document.getElementById('root');if(r&&!r.firstChild){var s=document.createElement('div');s.className='app-shell';r.appendChild(s);}})();";
    let css_len = compress_bytes(PLACEHOLDER_CSS, &out_dir.join("embedded.css.br"), quality);
    let js_len = compress_bytes(PLACEHOLDER_JS, &out_dir.join("embedded.js.br"), quality);
    write_embedded_module(out_dir, css_len, js_len);
}

#[cfg(feature = "gui")]
fn find_only_file_with_extension(directory: &Path, extension: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(directory).ok()?;
    let mut matches = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some(extension));
    let path = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(path)
}

#[cfg(feature = "gui")]
fn detect_js_runner() -> Option<&'static str> {
    let candidates: &[&str] = if cfg!(windows) {
        &["bun.exe", "bun", "npm.cmd", "npm", "pnpm.cmd", "pnpm"]
    } else {
        &["bun", "npm", "pnpm"]
    };
    candidates.iter().copied().find(|candidate| {
        Command::new(candidate)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// Compile and Brotli-embed the Solid browser chrome using the same asset
/// loading shape as AgencyZero's Blitz document factory.
#[cfg(feature = "gui")]
fn build_frontend() {
    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR"),
    );
    let frontend = manifest_dir.join("frontend");
    let dist = manifest_dir.join("dist");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let quality = if std::env::var("PROFILE").as_deref() == Ok("release") {
        9
    } else {
        2
    };

    let prebuilt = env_flag("CHUZZ_PREBUILT_FRONTEND");
    let skip_build = env_flag("CHUZZ_SKIP_FRONTEND_BUILD");

    if !prebuilt && !skip_build {
        let has_node_modules = frontend.join("node_modules").exists();
        if let Some(runner) = has_node_modules.then(detect_js_runner).flatten() {
            caps::turn("build browser UI");
            let mut command = Command::new(runner);
            command
                .args(["run", "build"])
                .current_dir(&frontend)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            let mut child = command
                .spawn()
                .unwrap_or_else(|error| panic!("failed to start {runner}: {error}"));
            caps::child(child.id());
            let stdout = child.stdout.take().expect("piped build stdout");
            let stderr = child.stderr.take().expect("piped build stderr");
            let runtime = nagoya::runtime::Runtime::new(2);
            let stdout =
                runtime.spawn(async move { caps::read_limited(stdout, caps::hard("input-bytes")) });
            let stderr =
                runtime.spawn(async move { caps::read_limited(stderr, caps::hard("input-bytes")) });
            let stdout = nagoya::block_on(stdout)
                .expect("build stdout task")
                .expect("build stdout read");
            let stderr = nagoya::block_on(stderr)
                .expect("build stderr task")
                .expect("build stderr read");
            let status = child.wait().expect("wait for browser UI build");
            caps::reaped(child.id());
            let output = std::process::Output {
                status,
                stdout,
                stderr,
            };
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let tail = stderr.lines().rev().take(30).collect::<Vec<_>>();
                panic!(
                    "Solid frontend build failed via `{runner} run build`:\n{}",
                    tail.into_iter().rev().collect::<Vec<_>>().join("\n")
                );
            }
        } else {
            let reason = if !has_node_modules {
                "apps/chuzz/frontend/node_modules is absent"
            } else {
                "none of bun, npm, or pnpm were found on PATH"
            };
            println!(
                "cargo:warning=skipping Solid frontend build ({reason}); reusing dist/ if present or embedding minimal placeholder"
            );
        }
    }

    let css_path = find_only_file_with_extension(&dist.join("static/css"), "css");
    let js_path = find_only_file_with_extension(&dist.join("static/js"), "js");

    match (css_path, js_path) {
        (Some(css_path), Some(js_path)) => {
            let css_len = compress_asset(&css_path, &out_dir.join("embedded.css.br"), quality);
            let js_len = compress_asset(&js_path, &out_dir.join("embedded.js.br"), quality);
            write_embedded_module(&out_dir, css_len, js_len);
        }
        _ if prebuilt => {
            panic!(
                "CHUZZ_PREBUILT_FRONTEND=1 was set, but {} does not contain static/css/*.css and static/js/*.js",
                dist.display()
            );
        }
        _ => {
            if !skip_build {
                println!(
                    "cargo:warning=apps/chuzz/dist not found; embedding minimal placeholder UI"
                );
            }
            write_placeholder_frontend(&out_dir, quality);
        }
    }

    for path in [
        "frontend/src",
        "frontend/local-ui/src",
        "frontend/local-ui/package.json",
        "frontend/package.json",
        "frontend/rsbuild.config.ts",
        "frontend/tsconfig.json",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
}

/// Keep unused framework load commands out of macOS binaries while izumo's
/// dependency graph is being cleared of WebKit. Remove this after `otool -L`
/// confirms the GUI binary has no WebKit load command.
fn strip_unused_frameworks() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo::rustc-link-arg-bins=-Wl,-dead_strip_dylibs");
}

fn main() {
    let _caps = caps::start(&[]);
    for name in [
        "APP_CAP_PROFILE",
        "APP_CAP_MAX_RSS",
        "APP_CAP_WARN_RSS",
        "APP_CAP_MAX_INPUT_BYTES",
        "APP_CAP_WARN_INPUT_BYTES",
        "APP_CAP_MAX_DECODED_BYTES",
        "APP_CAP_WARN_DECODED_BYTES",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    strip_unused_frameworks();
    stamp_build();
    // The Solid browser chrome, consumed only by `frontend.rs`, which is itself
    // behind `gui`. Building it unconditionally meant `cargo build --bin
    // chuzz-headless --no-default-features` shelled out to `bun run build` for
    // assets that binary never links, and then failed on any machine where
    // `apps/chuzz/frontend/node_modules` was not installed. That is every CI
    // runner using the headless-host action, which installs the site's
    // dependencies and has no reason to install this crate's. It took the whole
    // fleet's QA red.
    #[cfg(feature = "gui")]
    build_frontend();
}

#[cfg(feature = "gui")]
struct CappedWriter {
    file: std::fs::File,
    written: u64,
}
#[cfg(feature = "gui")]
impl std::io::Write for CappedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        caps::check(
            "decoded-bytes",
            self.written.saturating_add(bytes.len() as u64),
        );
        let count = self.file.write(bytes)?;
        self.written = self.written.saturating_add(count as u64);
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}
