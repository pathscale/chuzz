//! Standalone platform reference. No Chuzz profile, command bridge or control socket.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::window::WindowBuilder;
    use wry::{PageLoadEvent, WebViewBuilder};
    enum Message {
        Loaded,
        Result(String),
    }

    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (verify, bench, url) = match args.as_slice() {
        [] => (false, false, None),
        [arg] if arg == "--verify" => (true, false, None),
        [flag, arg] if flag == "--bench" && allowed(arg) => (false, true, Some(arg.as_str())),
        [arg] if arg == "chuzz:compare" => (false, false, None),
        [arg] if allowed(arg) => (false, false, Some(arg.as_str())),
        _ => {
            return Err(
                "usage: chuzz-system [http(s) URL | chuzz:compare | --verify | --bench URL]".into(),
            );
        }
    };
    let headless = verify || bench;
    let platform = if cfg!(target_os = "macos") {
        "WKWebView"
    } else if cfg!(target_os = "windows") {
        "WebView2"
    } else {
        "WebKitGTK"
    };
    let event_loop = EventLoopBuilder::<Message>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title(format!(
            "Chuzz / {platform} / {}",
            url.unwrap_or("Engine comparison")
        ))
        .with_visible(!headless)
        .build(&event_loop)?;
    let local = url.is_none();
    let builder = WebViewBuilder::new()
        .with_incognito(true)
        .with_general_autofill_enabled(false)
        .with_devtools(false)
        .with_autoplay(false)
        .with_permission_handler(|_| wry::PermissionResponse::Deny)
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .with_navigation_handler(move |s| {
            if local {
                s == "about:blank" || s.starts_with("data:text/html")
            } else {
                s == "about:blank" || allowed(&s)
            }
        })
        .with_on_page_load_handler(move |event, _| {
            if headless && matches!(event, PageLoadEvent::Finished) {
                let _ = proxy.send_event(Message::Loaded);
            }
        });
    let nav_start = std::time::Instant::now();
    let builder = match url {
        Some(address) => builder.with_url(address),
        None => builder.with_html(include_str!(
            "../../../apps/chuzz/src/engine_comparison.html"
        )),
    };
    #[cfg(not(target_os = "linux"))]
    let view = builder.build(&window)?;
    #[cfg(target_os = "linux")]
    let view = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().ok_or("missing GTK content area")?)?
    };
    let reply = event_loop.create_proxy();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    const CHECK: &str = r#"(function() {
        const pass = document.getElementById('check').textContent === 'PASS / 929572';
        const elapsed = parseFloat(document.getElementById('time').textContent);
        return pass && elapsed > 0 ? elapsed : -1;
    })()"#;
    let bench_url = url.map(str::to_owned);
    event_loop.run(move |event, _, flow| {
        *flow = if headless {
            ControlFlow::WaitUntil(deadline)
        } else {
            ControlFlow::Wait
        };
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                window_id,
                ..
            } if window.id() == window_id => *flow = ControlFlow::ExitWithCode(i32::from(headless)),
            Event::UserEvent(Message::Loaded) if bench => {
                let elapsed_ms = nav_start.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "{platform} {} {elapsed_ms:.1} ms",
                    bench_url.as_deref().unwrap_or("")
                );
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(Message::Loaded) => {
                let sender = reply.clone();
                if let Err(e) = view.evaluate_script_with_callback(CHECK, move |result| {
                    let _ = sender.send_event(Message::Result(result));
                }) {
                    eprintln!("{e}");
                    *flow = ControlFlow::ExitWithCode(1);
                }
            }
            Event::UserEvent(Message::Result(result)) => {
                if result.parse::<f64>().is_ok_and(|n| n.is_finite() && n > 0.) {
                    println!("{platform} PASS / 929572 / {result} ms");
                    *flow = ControlFlow::Exit;
                } else {
                    eprintln!("{platform} benchmark verification failed ({result})");
                    *flow = ControlFlow::ExitWithCode(1);
                }
            }
            _ if headless && std::time::Instant::now() >= deadline => {
                eprintln!("system webview timed out");
                *flow = ControlFlow::ExitWithCode(1);
            }
            _ => {}
        }
    })
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn allowed(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn main() {
    eprintln!("chuzz-system requires a macOS, Windows or Linux desktop");
    std::process::exit(2);
}
