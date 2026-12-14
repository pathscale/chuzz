# Chuzz

Chuzz is a Rust browser built on the Pathscale Blitz engine. Its default build
uses the native Blitz guest and a SolidJS interface. The optional `boa` feature
adds a JavaScript evaluator. Control sockets are available only on Unix.

## Compare page engines

The experimental `v8` feature links the V8 C++ engine through its Rust wrapper.
It is off by default. To compare Ekojit and V8 with a configured local engine
checkout, run the following from the repository root.

```sh
scripts/local-engine.sh run -p chuzz --bin chuzz-gui --features v8 -- --compare-engines
```

The first tab uses Ekojit and the second uses V8. Both open `chuzz:compare`,
a local arithmetic check with a repeat button. Pass a URL after
`--compare-engines` to open that page twice instead. The **Compare** button
opens the current URL in the other engine. Reloading or navigating a tab keeps
its engine. A plain Cargo build with `--features v8` compares Blitz and V8.

The tab label measures initial script execution in wall-clock milliseconds,
including any synchronous script fetches. Each tab loads its URL independently.
Use fixed inputs and check the output before comparing timings. For performance
measurements, build both engines together in release mode.

The V8 adapter currently supports classic scripts, promises, basic DOM updates
and targeted events. Modules and import maps return an error. Workers, timers,
storage and the full browser API are outside this experimental adapter.
Use trusted test pages.

### Platform reference window

For a full browser comparison, build the separate `chuzz-system` binary.
It uses Wry with WKWebView on macOS, WebView2 on Windows and WebKitGTK on Linux.
Its private webview has its own page, networking and storage. It has no Chuzz
command bridge. Linux needs the GTK 3 and WebKitGTK 4.1 development packages.

```sh
scripts/local-engine.sh build -p chuzz --bin chuzz-gui --features v8
cargo build -p chuzz-system --features system-webview
target/debug/chuzz-system --verify
scripts/compare-engines.sh
```

Pass the same HTTP(S) URL to the launcher to compare a specific page. For
release builds set `CHUZZ_COMPARE_BIN_DIR` to the release output directory.
You can also run `chuzz-system` alone, with an optional HTTP(S) URL.

## Normal startup

```sh
cargo run -p chuzz --bin chuzz-gui                  # opens a blank tab
cargo run -p chuzz --bin chuzz-gui -- example.com   # opens a bare hostname over HTTPS

```

A non-URL argument is not a search: anything that is neither a URL nor a hostname
does nothing, so a mistyped path cannot quietly navigate somewhere unrelated.

## Where the built binary lands

Chuzz's executable is `chuzz-gui`. It is this repository's counterpart to
AgencyZero's `az-gui`: the package in `apps/chuzz` and the binary it produces
share that name, the same way `apps/gui` produces `az-gui`. This is the binary to
run when you want the browser without going through cargo.

| What | Path |
| --- | --- |
| Release binary | `target/release/chuzz-gui` |
| Debug binary | `target/debug/chuzz-gui` |
| macOS bundle | `target/release/bundle/macos/Chuzz.app` |

```sh
./apps/chuzz/build-app.sh release    # builds, bundles, ad-hoc signs, prints the bundle path
./target/release/chuzz-gui           # or run the bare binary
```

The bundle's `Contents/MacOS/chuzz-gui` is a copy of `target/release/chuzz-gui` that has
been re-signed, so the two are the same build but differ in size and timestamp.
Compare `CFBundleShortVersionString` against `[workspace.package] version` if you
need to know which build a bundle came from; nothing else distinguishes them.

## Layout

The window is a Chrome-shaped shell: tab strip on top, toolbar under it, page filling the rest.

```text
apps/chuzz/src
  tauri_main.rs       the Tauri app: command surface, runtime, window
  browser.rs          tabs, session history, page sources, and the commands the chrome calls
  frontend.rs         the interface document: embedded Solid bundle, web-API shims
  document_loader.rs  the net provider, the web-API shim, and the headless capture path
  decode.rs           response bodies: gzip, brotli, and undecodable bytes
  nav.rs              what a typed string means: URL, bare hostname, or neither
  wasm_retired.rs     named refusal for retired WebAssembly entry points
  capture.rs          render a page to a PNG without a window (feature: capture, default on)
  dump.rs             write the node tree beside a capture (feature: capture, default on)

apps/chuzz/frontend   the interface itself: Solid, @pathscale/ui, and the local Layouts
crates/chuzz-control  built-in diagnostics and agent-control interface (in-process, no server)
```

## Two documents, not one

The browser UI is itself a Blitz document: a Solid application, compiled to a bundle and
embedded in the binary, running in its own Blitz script realm. Each tab's page is
a separate child document mounted inside a `<web-view>` element in that UI. Page markup and
browser markup never share a DOM, so a site's CSS cannot restyle the chrome and the chrome's
CSS cannot leak into the site.

The rendezvous between the two is an element id, `chuzz-page-{tabId}`. That lookup is what
decides whether a fetched page is ever attached, so it has a regression test rather than a
comment: when the identifier drifted, every site loaded correctly and rendered nothing.

Everything a browser decides rather than renders stays in this binary: tabs, session history,
address-bar interpretation, and error pages. The engine only reports that a navigation was
requested; `browser.rs` decides what the back and forward stacks look like afterwards.

## WebAssembly retirement

WebAssembly guest execution is unsupported. Both binaries reject `--wasm` and
`--capture-wasm` with `wasm-unsupported` and exit 2, even when their former
features are disabled. They do not read a module or create capture output.
Page and worker realms have no WebAssembly global. Direct use such as
`WebAssembly.instantiate(...)` raises `ReferenceError`; feature detection with
`typeof WebAssembly` returns `"undefined"`. HTML `application/wasm` script tags
are inert and their modules are not fetched.

## Rendering without a window

The inspection socket, every request it answers, its limits and how ps-qa uses it are documented in [docs/inspection.md](docs/inspection.md).

For interactive website QA, build the headless host with fonts and use the
compatible ps-qa ^0.9.4:

```sh
cargo build --release --bin chuzz-headless --no-default-features \
  --features capture,javascript,scrollbars,webp,system-fonts
ps-qa --app ../worktables.dev/tests/ps-qa/ps-qa.ron qa-hosted \
  --host target/release/chuzz-headless --page ../worktables.dev/dist \
  --checks ../worktables.dev/tests/ps-qa/checks
```

Linux source builds need `pkg-config`, `libfontconfig1-dev`, and a font catalogue
such as `fonts-dejavu-core`. The shared headless-host action normally downloads
the versioned Linux x86_64 release asset, verifies its published SHA-256, and
installs only the runtime font catalogue. If that asset is unavailable, the
action builds the same feature set from source. No desktop server is needed. The
`system-fonts` feature is optional for embedders supplying their own fonts, but
rendered website checks need real glyphs.

The host dispatches input through the shared `DocumentControl` implementation,
including pointer gestures, key-down/up, and scrolling. Once an action has been
applied, a page that continues animating does not turn it into a failed action
that a caller might repeat; subsequent inspection observes the resulting state.
WebSocket dispatch snapshots the registered listeners, so a listener removing
itself cannot skip another queued RPC waiting for the same connection to open.
Listeners removed before their turn are skipped; newly added listeners wait for
the next dispatch.

```sh
chuzz-gui --capture out.png https://example.com          # a fetched page

```

`CHUZZ_CAPTURE_TREE` is a path, not a flag: it writes the laid-out tree beside the PNG,
one line per node with absolute boxes, which is the only way to tell a layout fault from
a paint fault. `CHUZZ_CAPTURE_SCALE` sets the device pixel ratio, defaulting to 1; the
window runs at 2 on a retina display, so a capture at 1 cannot reproduce a whole class of
paint fault.

### Performance profile: `CHUZZ_PROFILE`

`CHUZZ_PROFILE=<path.json>` makes `chuzz-headless` write one wall-clock trace of the
whole stack in Chrome trace event format (open it in Perfetto or chrome://tracing).
Time 0 is the page's `performance.now()` origin. The file is streamed, so a killed
process still leaves a loadable trace. It records:

- load phases (instants), and each event-loop task as a `task` span: `script <url>`,
  `timer`, `microtasks`, `event <name>`, `lifecycle <name>`, `rAF+layout observers`,
  `host poll (fetch/gpu replies/callbacks)`; gaps between them are idle time
- ekojit: guest stacks sampled every 1 ms of guest wall time (`sample` instants with
  frame ids, leaf first, and a flame chart on the "guest stack" track; names are
  `function source:line@byte`), `gc` spans (args: bytes, allocations since the
  previous collection), `compile` spans (async/generator lowering, parse+codegen)
- host calls: DOM methods (`host`, b=1) and persistent-host intrinsics (`host`, b=2),
  with argument and result conversion as separate `host.convert` spans
- WebGPU: `gpuSend <op>` per command on the page thread, shader and pipeline
  creation (`gpu.compile`) and `queue.submit` on the WebGPU worker
- `performance.mark` / `performance.measure` from the page (`mark`)

With the variable unset nothing is recorded or allocated; each hook is one relaxed
atomic load. Older, narrower switches still exist: `EKOJIT_PROFILE` (budget-check
weighted guest samples, `EKOJIT_PROFILE_WINDOW` for windowed reports),
`EKOJIT_TRACE_GC`, `EKOJIT_TRACE_TERMINATION` and `CHUZZ_TRACE` (timestamped
loop and socket lines).

`scripts/render-check.sh` runs a corpus of pages through this and writes a PNG, a tree
dump and a log per page.

The capture flag needs the `capture` feature, which is on by default. It used to be off, and a
plain `cargo build` then produced a binary where `--capture` was silently not a flag at
all, which reads as the flag being broken rather than absent.

## Engine

Pathscale Blitz supplies HTML parsing, Stylo CSS, Taffy layout, networking, Vello rendering,
input, and accessibility. The renderer is Vello on wgpu, following AgencyZero's Blitz
performance thesis: Metal on macOS, with the Vulkan and D3D12 paths preserved for Linux and
Windows.

## Building the app

```sh
apps/chuzz/build-app.sh          # release, the default
apps/chuzz/build-app.sh debug    # unoptimised, for a backtrace
```

Writes `target/<profile>/bundle/macos/Chuzz.app`, ad-hoc signed. Drag it to
/Applications, or `open` it in place.

The icon is `apps/chuzz/icons/icon.icns`, committed. Its source is
`icons/icon.html`, which Chuzz renders itself: `apps/chuzz/icons/build-icon.sh`
rebuilds the icns and is only needed when the markup changes.
