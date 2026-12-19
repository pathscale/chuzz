use std::io::Read;

use crate::browser::Browser;

include!(concat!(env!("OUT_DIR"), "/chuzz_embedded.rs"));

const IPC_GUARD: &str =
    "if (!globalThis.__IZUMO__) { throw new Error('native IPC bridge is unavailable'); }\n";

fn decompress_asset(
    compressed: &[u8],
    expected_len: usize,
    label: &str,
    prefix: &str,
) -> Result<String, String> {
    let mut decoder = brotli::Decompressor::new(compressed, 4096);
    let mut decoded = String::with_capacity(prefix.len() + expected_len);
    decoded.push_str(prefix);
    decoder
        .read_to_string(&mut decoded)
        .map_err(|error| format!("could not decompress embedded {label}: {error}"))?;
    Ok(decoded)
}

const APP_SHELL_HTML: &str = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<style>
html, body {
  margin: 0;
  padding: 0;
  width: 100%;
  height: 100%;
  overflow: hidden;
  background: #090d12;
}
#chuzz-page-0 {
  display: block;
  width: 100%;
  height: 100%;
  border: 0;
}
</style>
</head>
<body><div id="chuzz-page-0"></div></body>
</html>"#;

pub fn document(browser: Browser, url: &str) -> Result<crate::page_document::PageDocument, String> {
    document_with_prelude(browser, url, None)
}

/// Frameless standalone game/app shell: mounts tab 0 edge-to-edge with no browser
/// URL bar or tab strip chrome.
pub fn app_document(
    browser: Browser,
    url: &str,
) -> Result<crate::page_document::PageDocument, String> {
    let base = blitz_traits::net::Url::parse(url).map_err(|error| error.to_string())?;
    let net = browser.net();
    let navigation = net.browser_initiator(base.clone());
    let document_net = std::sync::Arc::new(net.for_document(base.clone(), &navigation));
    let lifetime = blitz_dom::release::Teardown::new();
    let signal = blitz_traits::net::AbortSignal::default();
    let page_net = std::sync::Arc::new(crate::tab_resources::PageNet {
        net: std::sync::Arc::clone(&document_net),
        lifetime: std::sync::Arc::clone(&lifetime),
    });
    let config = blitz_dom::DocumentConfig {
        base_url: Some(url.to_owned()),
        net_provider: Some(page_net as _),
        teardown: Some(std::sync::Arc::clone(&lifetime)),
        abort_signal: Some(signal.clone()),
        html_parser_provider: Some(std::sync::Arc::new(blitz_html::HtmlProvider)),
        ..Default::default()
    };
    let host_config = crate::script_host::HostInstallContext {
        net: document_net,
        base: Some(base),
        deadline: std::time::Duration::from_secs(15),
        wake: crate::net_bridge::PageWake::default(),
        lifetime,
        signal,
        frame: None,
        session_backing: None,
    };
    let mut document = crate::page_document::PageDocument::from_html(
        std::sync::Arc::<str>::from(APP_SHELL_HTML),
        config,
        host_config,
    )?;
    document.set_initial_script_budget(std::time::Duration::from_secs(
        if cfg!(debug_assertions) { 60 } else { 30 },
    ))?;
    browser.install_document_lifecycle(&mut document);
    document.execute_scripts()?;
    Ok(document)
}

fn document_with_prelude(
    browser: Browser,
    url: &str,
    prelude: Option<&str>,
) -> Result<crate::page_document::PageDocument, String> {
    let css = decompress_asset(CHUZZ_CSS_BROTLI, CHUZZ_CSS_LEN, "CSS", "")?;
    let prefix = if prelude.is_some() { "" } else { IPC_GUARD };
    let javascript = decompress_asset(CHUZZ_JS_BROTLI, CHUZZ_JS_LEN, "JavaScript", prefix)?;
    let html = CHUZZ_SHELL_HTML
        .replacen(CHUZZ_CSS_MARKER, &css, 1)
        .replace(&format!("<script src=\"{CHUZZ_JS_URL}\"></script>"), "");
    let base = blitz_traits::net::Url::parse(url).map_err(|error| error.to_string())?;
    let net = browser.net();
    let navigation = net.browser_initiator(base.clone());
    let document_net = std::sync::Arc::new(net.for_document(base.clone(), &navigation));
    let lifetime = blitz_dom::release::Teardown::new();
    let signal = blitz_traits::net::AbortSignal::default();
    let page_net = std::sync::Arc::new(crate::tab_resources::PageNet {
        net: std::sync::Arc::clone(&document_net),
        lifetime: std::sync::Arc::clone(&lifetime),
    });
    let config = blitz_dom::DocumentConfig {
        base_url: Some(url.to_owned()),
        net_provider: Some(page_net as _),
        teardown: Some(std::sync::Arc::clone(&lifetime)),
        abort_signal: Some(signal.clone()),
        html_parser_provider: Some(std::sync::Arc::new(blitz_html::HtmlProvider)),
        ..Default::default()
    };
    let host_config = crate::script_host::HostInstallContext {
        net: document_net,
        base: Some(base),
        deadline: std::time::Duration::from_secs(15),
        wake: crate::net_bridge::PageWake::default(),
        lifetime,
        signal,
        frame: None,
        session_backing: None,
    };
    let mut document = crate::page_document::PageDocument::from_html(
        std::sync::Arc::<str>::from(html),
        config,
        host_config,
    )?;
    // Give chrome startup its finite native activation allowance.
    document.set_initial_script_budget(std::time::Duration::from_secs(
        if cfg!(debug_assertions) { 60 } else { 30 },
    ))?;
    // Install the browser hooks before evaluating any chrome code so every
    // script runs after its document runtime and native host are in place.
    browser.install_document_lifecycle(&mut document);
    document.eval("globalThis.__CHUZZ_BLITZ__ = true")?;
    if let Some(prelude) = prelude {
        document.eval(prelude)?;
    }
    // Finish parser-inserted shell scripts before the embedded bundle reads
    // the document or mounts Solid into its root.
    document.execute_scripts()?;
    if prelude.is_some() {
        // A supplied fixture bridge is already installed above.
        document.eval_named(&javascript, CHUZZ_JS_URL)?;
    } else {
        // Izumo installs IPC after the document factory returns and before its
        // first poll. Start the chrome after that installation so its client
        // selects the native bridge when it first imports the API module.
        document.defer_named_script(javascript.into(), CHUZZ_JS_URL.into());
    }
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blitz_dom::Document as _;
    use serde_json::json;

    const TEST_BRIDGE: &str = r#"
(function () {
  var tabs = [{ id: 0, title: 'Sample page', url: 'https://fixture.invalid/', status: 'complete', canGoBack: false, canGoForward: false }];
  var panel = { collapsed: true, sections: { page: true, history: true, network: false, console: false, debugging: true } };
  var status = { status: 'complete', url: 'https://fixture.invalid/', tabCount: 1, nodeCount: 0, transferred: '0 B' };
  globalThis.__IZUMO__ = {
    listen: function () { return Promise.resolve(function () {}); },
    invoke: function (cmd) {
      switch (cmd) {
        case 'list_tabs': return Promise.resolve(tabs);
        case 'active_tab_id': return Promise.resolve(0);
        case 'panel_state': return Promise.resolve(panel);
        case 'status': return Promise.resolve(status);
        case 'debug_log': return Promise.resolve([]);
        default: return Promise.resolve(null);
      }
    }
  };
})();
"#;

    #[test]
    // owner ruling: typed Arc<T> hand-off, concurrency only via nagoya/ps-st3; owner exception: test-only large stack for the embedded UI bundle.
    #[allow(clippy::disallowed_methods)]
    fn embedded_ui_bundle_builds_the_shell_and_page_mount() {
        std::thread::Builder::new()
            .name("chuzz-embedded-ui-test".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                let mut document = document_with_prelude(
                    Browser::new(None),
                    "https://fixture.invalid/",
                    Some(TEST_BRIDGE),
                )
                .expect("construct the UI with the registered page runtime");
                for _ in 0..8 {
                    document.poll(None);
                }
                assert_eq!(
                    document
                        .eval_json("document.querySelectorAll('.app-shell').length")
                        .expect("query the rendered shell"),
                    json!(1)
                );
                assert_eq!(
                    document
                        .eval_json("document.querySelectorAll('[id$=\"page-0\"]').length")
                        .expect("query the page mount"),
                    json!(1)
                );
                assert!(
                    crate::browser::page_node(&document.inner(), 0).is_some(),
                    "the shell could not find its page mount"
                );
                let mut inner = document.inner_mut();
                inner.set_viewport(blitz_traits::shell::Viewport::new(
                    1440,
                    960,
                    1.0,
                    blitz_traits::shell::ColorScheme::Dark,
                ));
                inner.resolve(0.0);
                let shell = inner.query_selector(".app-shell").unwrap().unwrap();
                let layout = inner.get_node(shell).unwrap().final_layout();
                assert!(layout.size.width > 1000.0);
                assert!(layout.size.height > 700.0);
                let mount = crate::browser::page_node(&inner, 0).expect("page mount");
                let mount_layout = inner.get_node(mount).unwrap().final_layout();
                assert!(
                    mount_layout.size.width > 1000.0 && mount_layout.size.height > 700.0,
                    "the page mount collapsed: {:?}",
                    mount_layout.size
                );
            })
            .expect("spawn embedded UI test on a 16 MiB stack")
            .join()
            .expect("embedded UI test thread panicked");
    }
}
