//! Read and drive a running chuzz window from the command line.
//!
//! ```text
//! cargo run -p chuzz-control --bin chuzz-inspect -- tree
//! cargo run -p chuzz-control --bin chuzz-inspect -- find settings
//! cargo run -p chuzz-control --bin chuzz-inspect -- click 4294967331
//! cargo run -p chuzz-control --bin chuzz-inspect -- overlap 4294967774 12884902369
//! cargo run -p chuzz-control --bin chuzz-inspect -- press 1362 28
//! ```
//!
//! Two layers, matching the two switches in Settings.
//!
//! The first is agent control: the semantic tree with every box, and pointer
//! and keyboard input through real hit testing. It is what a program driving
//! this window as a browser needs, and for most questions it is the better
//! evidence: a control the wrong size, or a title overlapping the button
//! beside it, is a number here rather than a judgement call.
//!
//! The second is deep debugging, and it exists because the first cannot answer
//! one question: whether any of it was *painted*. A stderr line saying a
//! document had been built was once taken as proof that it had, and two bugs
//! reached the user on the strength of it. `screenshot` closes that gap.
//!
//! ```text
//! CHUZZ_CONTROL=1 target/release/chuzz-gui                       # layer one
//! TAURI_BLITZ_DRIVER=127.0.0.1:0 \
//! TAURI_BLITZ_DRIVER_DESCRIPTOR=/tmp/chuzz-driver.json \
//! CHUZZ_CONTROL=1 target/release/chuzz-gui                       # both
//! ```

use std::collections::BTreeMap;

use chuzz_control::client::{Client, bounds, newest_descriptor, overlaps};
use chuzz_control::driver::{Driver, descriptor_from_env};
use serde_json::Value;

const USAGE: &str = "\
chuzz-inspect: read and drive a running chuzz window

    tree                       the semantic tree, indented, with boxes
    nodes                      the same nodes, one per line, unindented
    find <needle>              nodes whose role or name contains <needle>
    click <node-id>            a synthesised pointer press on a node's centre
    hover <x> <y>              a pointer move to window coordinates
    press <x> <y>              a pointer press at window coordinates
    set-value <node-id> <text> replace a text input's contents
    type <text>                type into the focused field, one key at a time
    key <key>                  one key, down then up (Enter, Escape, Backspace)
    overlap <node-a> <node-b>  whether two boxes intersect
    raw <json>                 one request, verbatim, answer printed as JSON

Diagnostics (the browser's other tool, `blitz.diagnostics`):
    console                    subscribe to console output and runtime errors
    metrics                    renderer metrics
    settle                     wait until the document is idle
    dom                        a DOM and layout snapshot
    diag <json>                one diagnostics request, verbatim

Deep debugging (needs the driver; see --driver):
    screenshot <out.png>       the window as it was painted, not as it is laid out

Options:
    --descriptor <path>        a specific control descriptor (default: newest)
    --driver <path>            the driver descriptor (default: $TAURI_BLITZ_DRIVER_DESCRIPTOR)
    --depth <n>                tree depth to request (default: 40)
    --root <node-id>           subtree to report (default: the document)
    --all                      keep zero-sized and hidden nodes (default: drop)
    --tab-id <id>              select a page by stable numeric tab ID
    --chrome                   select chrome explicitly
    --generation <n>           mounted generation returned by tree/targets
    --document-id <id>         document identity returned by tree/targets
    --all-targets              console from every target
    --after-sequence <n>       replay console after a journal sequence
    targets                    list chrome and tabs with mounted identities
";

struct Options {
    descriptor: Option<String>,
    driver: Option<String>,
    depth: u32,
    root: Option<u64>,
    all: bool,
    tab_id: Option<u64>,
    chrome: bool,
    generation: Option<u64>,
    document_id: Option<u64>,
    all_targets: bool,
    after_sequence: Option<u64>,
    command: Vec<String>,
}

fn parse_options() -> Result<Options, String> {
    let mut options = Options {
        descriptor: None,
        driver: None,
        depth: 40,
        root: None,
        all: false,
        tab_id: None,
        chrome: false,
        generation: None,
        document_id: None,
        all_targets: false,
        after_sequence: None,
        command: Vec::new(),
    };
    let mut args = std::env::args().skip(1);
    app_caps::stage("parse inspection options");
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--descriptor" => options.descriptor = Some(value("--descriptor")?),
            "--driver" => options.driver = Some(value("--driver")?),
            "--depth" => {
                options.depth = value("--depth")?
                    .parse()
                    .map_err(|_| "--depth takes a number".to_owned())?
            }
            "--root" => {
                options.root = Some(
                    value("--root")?
                        .parse()
                        .map_err(|_| "--root takes a node id".to_owned())?,
                )
            }
            "--all" => options.all = true,
            "--tab-id" => {
                options.tab_id = Some(
                    value("--tab-id")?
                        .parse()
                        .map_err(|_| "--tab-id takes a number")?,
                )
            }
            "--chrome" => options.chrome = true,
            "--generation" => {
                options.generation = Some(
                    value("--generation")?
                        .parse()
                        .map_err(|_| "--generation takes a number")?,
                )
            }
            "--document-id" => {
                options.document_id = Some(
                    value("--document-id")?
                        .parse()
                        .map_err(|_| "--document-id takes a number")?,
                )
            }
            "--all-targets" => options.all_targets = true,
            "--after-sequence" => {
                options.after_sequence = Some(
                    value("--after-sequence")?
                        .parse()
                        .map_err(|_| "--after-sequence takes a number")?,
                )
            }
            "-h" | "--help" => return Err(USAGE.to_owned()),
            _ => options.command.push(arg),
        }
    }
    if options.command.is_empty() {
        return Err(USAGE.to_owned());
    }
    if options.tab_id.is_some() && options.chrome {
        return Err("--tab-id and --chrome are mutually exclusive".into());
    }
    if options.generation.is_some() != options.document_id.is_some() {
        return Err("--generation and --document-id must be supplied together".into());
    }
    if options.all_targets && (options.tab_id.is_some() || options.chrome) {
        return Err("--all-targets cannot be combined with --tab-id or --chrome".into());
    }
    if (options.all_targets || options.after_sequence.is_some()) && options.command[0] != "console"
    {
        return Err("--all-targets and --after-sequence require console".into());
    }
    Ok(options)
}

/// Two decimals, trailing zeros dropped.
///
/// The runtime measures in `f32` and widens, so a box that is exactly 38.88
/// arrives as 38.880001. Printing the full expansion buries the number that
/// matters in noise that means nothing.
fn round(value: f64) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0" } else { text }.to_owned()
}

/// A node's box, or that it has none.
fn box_of(node: &Value) -> String {
    match bounds(node) {
        Some([x, y, width, height]) => format!(
            "{}x{} at {},{}",
            round(width),
            round(height),
            round(x),
            round(y)
        ),
        None => "no box".to_owned(),
    }
}

fn describe(node: &Value) -> String {
    let id = node["id"].as_u64().unwrap_or_default();
    let role = node["role"].as_str().unwrap_or("?");
    let name = node["name"].as_str().unwrap_or_default();
    let name = if name.chars().count() > 60 {
        format!("{}...", name.chars().take(57).collect::<String>())
    } else {
        name.to_owned()
    };
    let named = if name.is_empty() {
        String::new()
    } else {
        format!(" {name:?}")
    };
    let mut flags = String::new();
    if node["visible"] == Value::Bool(false) {
        flags.push_str(" hidden");
    }
    if node["enabled"] == Value::Bool(false) {
        flags.push_str(" disabled");
    }
    if node["selected"] == Value::Bool(true) {
        flags.push_str(" selected");
    }
    format!("#{id} {role}{named} [{}]{flags}", box_of(node))
}

/// Whether a node is worth printing.
///
/// A snapshot is mostly `0x0 at 0,0` nodes: `@pathscale/ui` mounts portals,
/// dialogs and menus up front and hides them, so the interesting twenty lines
/// sit inside three hundred. `--all` keeps them for the case where the question
/// is why something that should be on screen is not.
fn is_interesting(node: &Value) -> bool {
    bounds(node).is_some_and(|[_, _, width, height]| width > 0.0 && height > 0.0)
}

fn print_tree(nodes: &[Value], all: bool) {
    let mut children: BTreeMap<u64, Vec<&Value>> = BTreeMap::new();
    let mut roots: Vec<&Value> = Vec::new();
    app_caps::check("cache-entries", nodes.len() as u64);
    let known: std::collections::HashSet<u64> = nodes
        .iter()
        .filter_map(|node| node["id"].as_u64())
        .collect();
    for node in nodes {
        match node["parent"].as_u64() {
            Some(parent) if known.contains(&parent) => {
                children.entry(parent).or_default().push(node)
            }
            _ => roots.push(node),
        }
    }

    fn walk(node: &Value, indent: usize, children: &BTreeMap<u64, Vec<&Value>>, all: bool) {
        let show = all || is_interesting(node);
        if show {
            println!("{}{}", "  ".repeat(indent), describe(node));
        }
        let id = node["id"].as_u64().unwrap_or_default();
        for child in children.get(&id).into_iter().flatten() {
            // A hidden container is skipped but its children are not
            // re-indented away: an element that is on screen inside an
            // ancestor reported as hidden is exactly the kind of thing worth
            // seeing.
            walk(child, if show { indent + 1 } else { indent }, children, all);
        }
    }

    for root in roots {
        walk(root, 0, &children, all);
    }
}

/// The deep-debugging commands, which use the driver rather than the control
/// socket and so are answered before a control connection is even opened.
fn run_driver(options: &Options) -> Result<bool, Box<dyn std::error::Error>> {
    if options.command[0] != "screenshot" || options.tab_id.is_some() || options.chrome {
        return Ok(false);
    }
    let descriptor = options
        .driver
        .clone()
        .map(std::path::PathBuf::from)
        .or_else(descriptor_from_env)
        .ok_or(
            "no driver descriptor. Start the browser with TAURI_BLITZ_DRIVER=127.0.0.1:0 and \
             TAURI_BLITZ_DRIVER_DESCRIPTOR=<path>, or pass --driver <path>.",
        )?;
    let output = options
        .command
        .get(1)
        .ok_or("screenshot needs an output path")?;
    let driver = Driver::connect(&descriptor)?;
    let png = driver.screenshot()?;
    std::fs::write(output, &png)?;
    println!("wrote {output} ({} bytes)", png.len());
    Ok(true)
}

async fn run(options: Options) -> Result<(), Box<dyn std::error::Error>> {
    app_caps::turn("inspection command");
    if run_driver(&options)? {
        return Ok(());
    }
    let descriptor = match &options.descriptor {
        Some(path) => std::path::PathBuf::from(path),
        None => newest_descriptor()?,
    };
    let mut client = Client::connect(&descriptor).await?;
    if let Some(id) = options.tab_id {
        client.select_tab(id);
    } else if options.chrome {
        client.select_chrome();
    }
    if let (Some(generation), Some(document_id)) = (options.generation, options.document_id) {
        client.set_expected_identity(generation, document_id);
    }

    let command = options.command[0].as_str();
    let argument = |index: usize| -> Result<&str, String> {
        options
            .command
            .get(index)
            .map(String::as_str)
            .ok_or_else(|| format!("{command} needs {index} argument(s)"))
    };

    match command {
        // The diagnostics tool is what reports a page's own JS errors. Without
        // it a thrown TypeError only reaches stdout, where it is indistinguishable
        // from the renderer's own logging.
        "targets" => println!(
            "{}",
            serde_json::to_string_pretty(&client.targets().await?)?
        ),
        "console" => {
            let mut request = serde_json::json!({
                "command": "observe",
                "params": {"streams": ["console", "runtimeErrors"]}
            });
            if options.all_targets {
                request["allTargets"] = true.into();
            }
            if let Some(sequence) = options.after_sequence {
                request["afterSequence"] = sequence.into();
            }
            let response = client.diagnostics(request).await?;
            if response["result"] == "error" {
                return Err(format!("observe failed: {}", response["value"]).into());
            }
            println!("{}", serde_json::to_string(&response)?);
            loop {
                println!(
                    "{}",
                    serde_json::to_string(&client.next_notification().await?)?
                );
            }
        }
        "capture" | "screenshot" => {
            use base64::Engine as _;
            let response = client
                .diagnostics(serde_json::json!({
                    "command": "capture", "params": {"nodeId": options.root, "scale": 1.0}
                }))
                .await?;
            if response["result"] != "captured" {
                return Err(format!("capture failed: {response}").into());
            }
            let image: blitz_control_protocol::CapturedImage =
                serde_json::from_value(response["value"].clone())?;
            let rgba = base64::engine::general_purpose::STANDARD.decode(image.rgba_base64)?;
            let output = argument(1)?;
            let mut encoder = png::Encoder::new(
                std::io::BufWriter::new(std::fs::File::create(output)?),
                image.width,
                image.height,
            );
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&rgba)?;
            writer.finish()?;
            println!("wrote {output}");
        }
        "metrics" => {
            let request = serde_json::json!({"command": "metrics"});
            println!(
                "{}",
                serde_json::to_string_pretty(&client.diagnostics(request).await?)?
            );
        }
        "settle" => {
            let request = serde_json::json!({"command": "waitForIdle"});
            println!(
                "{}",
                serde_json::to_string_pretty(&client.diagnostics(request).await?)?
            );
        }
        "dom" => {
            let request = serde_json::json!({
                "command": "snapshot",
                "params": {
                    "includeDom": true,
                    "includeLayout": true,
                    "includeComputedStyle": false
                }
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&client.diagnostics(request).await?)?
            );
        }
        "diag" => {
            let request: Value = serde_json::from_str(argument(1)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&client.diagnostics(request).await?)?
            );
        }
        "raw" => {
            let request: Value = serde_json::from_str(argument(1)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&client.call(request).await?)?
            );
        }
        "click" => {
            let node_id: u64 = argument(1)?.parse()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&client.click(node_id).await?)?
            );
        }
        "set-value" => {
            let node_id: u64 = argument(1)?.parse()?;
            client.set_value(node_id, argument(2)?).await?;
            println!("set #{node_id}");
        }
        "type" => {
            client.type_text(argument(1)?).await?;
            println!("typed {:?}", argument(1)?);
        }
        "key" => {
            let key = argument(1)?;
            // The code is the physical key; for the ones worth typing from a
            // command line it is the name with `Key`/nothing in front, and
            // guessing beats making every caller pass both.
            let code = match key {
                "Enter" => "Enter".to_owned(),
                "Escape" => "Escape".to_owned(),
                "Tab" => "Tab".to_owned(),
                other if other.len() == 1 => format!("Key{}", other.to_uppercase()),
                other => other.to_owned(),
            };
            client.key(key, &code).await?;
            println!("pressed {key}");
        }
        "hover" => {
            let x: f64 = argument(1)?.parse()?;
            let y: f64 = argument(2)?.parse()?;
            client.hover(x, y).await?;
            println!("hovered at {x},{y}");
        }
        "press" => {
            let x: f64 = argument(1)?.parse()?;
            let y: f64 = argument(2)?.parse()?;
            client.press(x, y).await?;
            println!("pressed at {x},{y}");
        }
        "tree" | "nodes" | "find" | "overlap" => {
            let page = client.inspect(options.root, options.depth).await?;
            if let Some(context) = page.get("context") {
                eprintln!("identity={}", serde_json::to_string(context)?);
            }
            let nodes = page["nodes"].as_array().cloned().unwrap_or_default();
            match command {
                "tree" => {
                    println!("nodes={} focused={}", nodes.len(), page["focusedNode"]);
                    print_tree(&nodes, options.all);
                }
                "nodes" => {
                    for node in nodes
                        .iter()
                        .filter(|node| options.all || is_interesting(node))
                    {
                        println!("{}", describe(node));
                    }
                }
                "find" => {
                    let needle = argument(1)?.to_lowercase();
                    for node in &nodes {
                        let haystack = format!(
                            "{} {}",
                            node["role"].as_str().unwrap_or_default(),
                            node["name"].as_str().unwrap_or_default()
                        )
                        .to_lowercase();
                        if haystack.contains(&needle) {
                            println!("{}", describe(node));
                        }
                    }
                }
                "overlap" => {
                    let first: u64 = argument(1)?.parse()?;
                    let second: u64 = argument(2)?.parse()?;
                    let find = |wanted: u64| {
                        nodes
                            .iter()
                            .find(|node| node["id"].as_u64() == Some(wanted))
                            .ok_or_else(|| format!("node {wanted} is not in the snapshot"))
                    };
                    let (first, second) = (find(first)?, find(second)?);
                    let (Some(a), Some(b)) = (bounds(first), bounds(second)) else {
                        return Err(
                            "one of the nodes has no box, so they cannot be compared".into()
                        );
                    };
                    let verdict = if overlaps(a, b) { "OVERLAP" } else { "clear" };
                    println!("{verdict}\n  {}\n  {}", describe(first), describe(second));
                }
                _ => unreachable!(),
            }
        }
        other => return Err(format!("unknown command {other}\n\n{USAGE}").into()),
    }
    Ok(())
}

#[path = "app_caps/mod.rs"]
mod app_caps;

fn main() {
    let _caps = app_caps::start(&[]);
    #[cfg(feature = "server")]
    if [
        "rss",
        "cpu-secs",
        "wall-secs",
        "open-files",
        "procs",
        "threads",
    ]
    .iter()
    .any(|name| app_caps::configured(name))
    {
        struct ProcessCapsTimer {
            deadline: nagoya::time::Sleep,
        }
        impl std::future::Future for ProcessCapsTimer {
            type Output = ();
            fn poll(
                self: std::pin::Pin<&mut Self>,
                cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<()> {
                let timer = self.get_mut();
                if std::future::Future::poll(std::pin::Pin::new(&mut timer.deadline), cx).is_ready()
                {
                    app_caps::stage("inspection command");
                    timer.deadline = nagoya::time::sleep(std::time::Duration::from_secs(1));
                    let _ = std::future::Future::poll(std::pin::Pin::new(&mut timer.deadline), cx);
                }
                std::task::Poll::Pending
            }
        }
        let runtime = nagoya::runtime::Runtime::new(1);
        drop(runtime.spawn(ProcessCapsTimer {
            deadline: nagoya::time::sleep(std::time::Duration::from_secs(1)),
        }));
    }
    let options = match parse_options() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    // One connection doing one thing. The client owns a reactor of its own, so
    // this only has to drive the future to completion.
    if let Err(error) = nagoya::block_on(run(options)) {
        eprintln!("chuzz-inspect: {error}");
        std::process::exit(1);
    }
}
