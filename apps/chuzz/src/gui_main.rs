// Do not open a console window alongside the browser on Windows.
#![cfg_attr(all(not(test), target_os = "windows"), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

// The modules live in the library beside this binary, because the headless
// host is the same browser and compiles the same tree. See `lib.rs`.
#[cfg(feature = "capture")]
use chuzz::capture;
use chuzz::{browser, frontend, nav};

use browser::Browser;

#[derive(Clone, Debug)]
struct AppMode {
    dir: PathBuf,
    title: String,
    identifier: String,
    initial_path: String,
    width: f64,
    height: f64,
    steam_app_id: Option<String>,
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn read_steam_app_id(dir: &Path) -> Option<String> {
    let candidates = [
        dir.join("steam_appid.txt"),
        dir.parent()
            .map(|parent| parent.join("steam_appid.txt"))
            .unwrap_or_default(),
    ];
    for candidate in candidates {
        if candidate.is_file()
            && let Ok(text) = std::fs::read_to_string(&candidate)
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn discover_bundled_app_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    // macOS .app bundle: Contents/MacOS/<bin> -> Contents/Resources/dist
    if let Some(contents_dir) = exe_dir.parent() {
        let macos_dist = contents_dir.join("Resources").join("dist");
        if macos_dist.join("index.html").is_file() {
            return Some(macos_dist);
        }
    }
    // Flat Steam depot layout: <depot>/chuzz-gui beside <depot>/dist
    let sibling_dist = exe_dir.join("dist");
    if sibling_dist.join("index.html").is_file() {
        return Some(sibling_dist);
    }
    None
}

fn resolve_app_mode(args: &[String]) -> Result<Option<AppMode>, String> {
    let explicit_dir = flag_value(args, "--app-dir")
        .or_else(|| env_non_empty("CHUZZ_APP_DIR"))
        .map(PathBuf::from);
    let dir = match explicit_dir {
        Some(path) => path,
        None => match discover_bundled_app_dir() {
            Some(path) => path,
            None => return Ok(None),
        },
    };
    if !dir.join("index.html").is_file() {
        return Err(format!(
            "app directory {} does not contain index.html",
            dir.display()
        ));
    }
    let title = flag_value(args, "--app-title")
        .or_else(|| env_non_empty("CHUZZ_APP_TITLE"))
        .unwrap_or_else(|| "Chuzz".to_owned());
    let identifier = flag_value(args, "--app-id")
        .or_else(|| env_non_empty("CHUZZ_APP_ID"))
        .unwrap_or_else(|| "com.pathscale.chuzz.app".to_owned());
    let initial_path = flag_value(args, "--app-path")
        .or_else(|| env_non_empty("CHUZZ_APP_PATH"))
        .unwrap_or_else(|| "/".to_owned());
    let width = flag_value(args, "--app-width")
        .or_else(|| env_non_empty("CHUZZ_APP_WIDTH"))
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| *value >= 640.0)
        .unwrap_or(1440.0);
    let height = flag_value(args, "--app-height")
        .or_else(|| env_non_empty("CHUZZ_APP_HEIGHT"))
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| *value >= 480.0)
        .unwrap_or(900.0);
    let steam_app_id = read_steam_app_id(&dir);

    Ok(Some(AppMode {
        dir,
        title,
        identifier,
        initial_path,
        width,
        height,
        steam_app_id,
    }))
}

fn positional_startup_url(args: &[String]) -> Option<blitz_traits::net::Url> {
    const VALUED_FLAGS: [&str; 7] = [
        "--app-dir",
        "--app-title",
        "--app-id",
        "--app-path",
        "--app-width",
        "--app-height",
        "--control-socket",
    ];
    let mut skip_next = false;
    for argument in args.iter().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if VALUED_FLAGS.contains(&argument.as_str()) {
            skip_next = true;
            continue;
        }
        if argument.starts_with("--") {
            continue;
        }
        if let Some(request) = nav::request_from_input(argument) {
            return Some(request.url);
        }
    }
    None
}

fn window_spec(app_mode: Option<&AppMode>) -> izumo::WindowSpec {
    if let Some(app) = app_mode {
        return izumo::WindowSpec {
            label: "main".to_owned(),
            identifier: app.identifier.clone(),
            url: "chuzz://app/".to_owned(),
            title: app.title.clone(),
            width: app.width,
            height: app.height,
            min_width: Some(960.0),
            min_height: Some(640.0),
            resizable: true,
            visible: false,
            transparent: false,
            hidden_title: false,
            background_color: Some([9, 13, 18, 255]),
            ..Default::default()
        };
    }
    izumo::WindowSpec {
        label: "main".to_owned(),
        identifier: "com.pathscale.chuzz".to_owned(),
        url: "chuzz://ui/".to_owned(),
        title: "Chuzz".to_owned(),
        width: 1440.0,
        height: 960.0,
        min_width: Some(960.0),
        min_height: Some(640.0),
        resizable: true,
        visible: false,
        transparent: false,
        title_bar_style: izumo::TitleBarStyle::Overlay,
        hidden_title: true,
        background_color: Some([9, 13, 18, 255]),
        ..Default::default()
    }
}

fn control_override_enabled(args: &[String]) -> bool {
    matches!(
        std::env::var("CHUZZ_CONTROL").ok().as_deref(),
        Some("1") | Some("true") | Some("on")
    ) || args
        .iter()
        .any(|arg| arg == "--control" || arg == "--control-socket")
}

#[global_allocator]
static ALLOC: rusty_alloc::RustyAlloc = rusty_alloc::RustyAlloc;

#[path = "bin_caps.rs"]
mod app_caps;

mod memory_cap;

fn main() {
    chuzz::wasm_retired::reject_flags();
    chuzz::platform_hardening::startup();
    chuzz::sandbox::startup();
    memory_cap::start();
    let _caps = app_caps::start(&[]);
    chuzz::tune_allocator();
    // Before any of the entry points below can reach the network. See the
    // function's own comment for why the provider is named here rather than
    // left to the resolution.
    chuzz::install_crypto_provider();
    chuzz::install_connect_overrides();

    // Keep the process worker pool and socket reactor alive for captures,
    // page loads, and cookie persistence.
    let _runtime = nagoya::runtime::background();
    let _reactor = nagoya::reactor::Reactor::start().unwrap_or_else(|error| {
        eprintln!("chuzz: could not start the network reactor: {error}");
        std::process::exit(1);
    });

    #[cfg(feature = "capture")]
    if let Some(index) = std::env::args().position(|arg| arg == "--capture") {
        let args: Vec<String> = std::env::args().collect();
        let output = args.get(index + 1).cloned().unwrap_or_else(|| {
            eprintln!("chuzz: --capture needs an output path");
            std::process::exit(2);
        });
        let url = args
            .iter()
            .enumerate()
            .skip(1)
            .find(|(position, arg)| {
                *position != index && *position != index + 1 && !arg.starts_with("--")
            })
            .map(|(_, arg)| arg.clone())
            .unwrap_or_else(|| nav::HOME_URL.to_owned());
        let (width, height) = capture::capture_viewport();
        let result = nagoya::block_on(capture::capture(
            &url,
            width,
            height,
            std::path::Path::new(&output),
        ));
        match result {
            Ok(()) => println!("chuzz: wrote {output}"),
            Err(error) => {
                eprintln!("chuzz: capture failed: {error}");
                std::process::exit(1);
            }
        }
        return;
    }

    // Worker tasks use the process pool and need no UI-thread runtime guard.
    // Attaching a page starts its subresource loads on this thread.
    let arguments: Vec<String> = std::env::args().collect();
    let app_mode = match resolve_app_mode(&arguments) {
        Ok(mode) => mode,
        Err(error) => {
            eprintln!("chuzz: {error}");
            std::process::exit(2);
        }
    };

    let startup = if let Some(app) = app_mode.as_ref() {
        if let Some(steam_id) = app.steam_app_id.as_deref() {
            eprintln!("chuzz: steam_appid={steam_id}");
        }
        let origin = match nagoya::block_on(chuzz::page_server::start(&app.dir)) {
            Ok(origin) => origin,
            Err(error) => {
                eprintln!(
                    "chuzz: could not start local app server for {}: {error}",
                    app.dir.display()
                );
                std::process::exit(1);
            }
        };
        let base_url = match blitz_traits::net::Url::parse(&origin) {
            Ok(url) => url,
            Err(error) => {
                eprintln!("chuzz: invalid local app origin {origin}: {error}");
                std::process::exit(1);
            }
        };
        let target_url = if app.initial_path == "/" || app.initial_path.is_empty() {
            base_url
        } else {
            match base_url.join(&app.initial_path) {
                Ok(url) => url,
                Err(error) => {
                    eprintln!("chuzz: invalid --app-path {}: {error}", app.initial_path);
                    std::process::exit(2);
                }
            }
        };
        eprintln!(
            "chuzz: app mode serving {} at {}",
            app.dir.display(),
            target_url
        );
        Some(target_url)
    } else {
        positional_startup_url(&arguments)
    };
    let is_app_mode = app_mode.is_some();
    let compare = arguments.iter().any(|arg| arg == "--compare-engines");
    let startup = startup
        .or_else(|| compare.then(|| blitz_traits::net::Url::parse("chuzz:compare").unwrap()));
    if compare && (!cfg!(feature = "v8") || is_app_mode) {
        eprintln!("--compare-engines requires a v8 build outside app mode");
        std::process::exit(2);
    }
    #[cfg(feature = "v8")]
    let reference = startup
        .as_ref()
        .filter(|_| compare)
        .map(ToString::to_string);
    let browser = Arc::new(Browser::new(startup));

    let cookie_directory = chuzz::cookie_store::profile_directory().join("cookies");
    if let Err(error) = nagoya::block_on(browser.open_cookie_profile(cookie_directory)) {
        eprintln!("chuzz: could not open browser cookies: {error}");
        std::process::exit(1);
    }

    let document_browser = Arc::clone(&browser);
    izumo::set_document_factory(move |url| {
        let document = if is_app_mode {
            frontend::app_document(document_browser.as_ref().clone(), url)?
        } else {
            frontend::document(document_browser.as_ref().clone(), url)?
        };
        let host = document.application_host();
        Ok(izumo::ApplicationDocument::new(Box::new(document), host))
    });

    let setup_browser = Arc::clone(&browser);
    let builder = izumo::App::builder()
        .manage(Arc::clone(&browser))
        .commands(browser::commands(Arc::clone(&browser)))
        .window(window_spec(app_mode.as_ref()));

    // izumo owns the standard menu bar and forwards Edit keystrokes through
    // winit's focused responder. The chrome owns View Source for the active tab.
    #[cfg(target_os = "macos")]
    let builder = {
        let menu_handle = builder.handle();
        let menu_browser = Arc::clone(&browser);
        let menu_title = app_mode
            .as_ref()
            .map(|app| app.title.as_str())
            .unwrap_or("Chuzz");
        builder.menu(
            izumo::MenuBar::new(menu_title)
                .on_menu_event(izumo::menu_id::VIEW_SOURCE, move || {
                    let _ = menu_handle.emit(izumo::menu_id::VIEW_SOURCE, ());
                })
                .on_menu_override(izumo::menu_id::CLOSE, move || {
                    browser::close_active_tab(Arc::clone(&menu_browser));
                }),
        )
    };

    let result = builder
        .setup(move |app| {
            setup_browser.attach_app(app.clone());
            #[cfg(feature = "v8")]
            if let Some(url) = reference.as_ref() {
                browser::open_v8_comparison(Arc::clone(&setup_browser), url.clone())?;
            }
            // The Settings switches, as they were left, with `CHUZZ_CONTROL`
            // able to force inspection on but never off. That asymmetry is the
            // way back in: a window whose stored choice left inspection off can
            // still be started with the variable and reached.
            let control_flag = control_override_enabled(&arguments);
            let stored = browser::stored_diagnostics();
            izumo::apply_runtime_debug_options(izumo::RuntimeDebugOptions {
                inspection_and_agent_control: control_flag || stored.inspection,
                deep_intrusive_profiling: stored.profiling,
            })
            .map_err(|error| format!("could not configure Blitz diagnostics: {error}"))?;
            app.show()?;
            Ok(())
        })
        .run();

    // Drain persistence before reporting a startup or event-loop failure too.
    if let Err(error) = nagoya::block_on(browser.flush_cookie_store()) {
        eprintln!("chuzz: could not flush browser cookies: {error}");
    }
    if let Err(error) = result {
        eprintln!("chuzz: browser failed: {error}");
        std::process::exit(1);
    }
}
