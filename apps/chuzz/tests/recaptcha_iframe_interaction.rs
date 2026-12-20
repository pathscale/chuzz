//! End-to-end offline regression test for reCAPTCHA iframe interaction inside
//! a nested `chrome -> scrolled parent page -> anchor iframe + bframe popup iframe`
//! sub-document hierarchy, including parked Dedicated Worker `XMLHttpRequest`
//! over `MessagePort`, dynamic challenge popup unhide/resize/click, and hidden
//! `<textarea name="g-recaptcha-response">` `#captcha-form.submit()`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::events::{
    BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, Point, PointerCoords,
    PointerDetails, UiEvent,
};
use blitz_traits::keyboard_types::Modifiers;
use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};
use blitz_traits::shell::{ColorScheme, ShellProvider, Viewport};

#[derive(Default)]
struct RecordingShell {
    redraws: Mutex<u64>,
}

impl ShellProvider for RecordingShell {
    fn request_redraw(&self) {
        *self.redraws.lock().unwrap() += 1;
    }
}

#[derive(Default)]
struct RecordingNavigation {
    submitted_urls: Mutex<Vec<String>>,
}

impl NavigationProvider for RecordingNavigation {
    fn navigate_to(&self, options: NavigationOptions) {
        let req = options.into_request();
        self.submitted_urls.lock().unwrap().push(req.url.to_string());
    }
}

struct StaticIframeNetProvider {
    routes: Arc<HashMap<String, &'static str>>,
}

impl StaticIframeNetProvider {
    fn new(routes: HashMap<String, &'static str>) -> Self {
        Self {
            routes: Arc::new(routes),
        }
    }
}

impl NetProvider for StaticIframeNetProvider {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        if let Some(body) = self.routes.get(&url) {
            handler.bytes(url, Bytes::from_static(body.as_bytes()));
        }
    }

    fn for_child_document(&self, _url: url::Url) -> Option<Arc<dyn NetProvider>> {
        Some(Arc::new(Self {
            routes: Arc::clone(&self.routes),
        }))
    }
}

fn window_pointer_event(
    x: f32,
    y: f32,
    button: MouseEventButton,
    buttons: MouseEventButtons,
) -> BlitzPointerEvent {
    BlitzPointerEvent {
        id: BlitzPointerId::Mouse,
        is_primary: true,
        coords: PointerCoords {
            page_x: x,
            page_y: y,
            screen_x: x,
            screen_y: y,
            client_x: x,
            client_y: y,
        },
        button,
        buttons,
        mods: Modifiers::empty(),
        details: PointerDetails::default(),
        element: Point::default(),
        active_pointers: Default::default(),
    }
}

#[test]
fn recaptcha_anchor_hover_focus_click_worker_xhr_challenge_and_form_submit_work_end_to_end() {
    chuzz::install_crypto_provider();
    const ANCHOR_URL: &str = "https://sorry.invalid/recaptcha/api2/anchor";
    const BFRAME_URL: &str = "https://sorry.invalid/recaptcha/api2/bframe";

    let anchor_html = r#"<!doctype html>
<html>
<head>
<style>
  html, body { margin: 0; padding: 0; width: 304px; height: 78px; }
  #rc-anchor-container { position: relative; width: 300px; height: 74px; }
  #recaptcha-anchor {
    position: absolute;
    left: 12px;
    top: 20px;
    width: 28px;
    height: 28px;
    display: block;
  }
  .recaptcha-checkbox-border {
    position: absolute;
    left: 0;
    top: 0;
    width: 28px;
    height: 28px;
  }
  .recaptcha-checkbox-checkmark {
    position: absolute;
    left: 6px;
    top: 6px;
    width: 16px;
    height: 16px;
  }
</style>
</head>
<body>
  <div id="rc-anchor-container">
    <span id="recaptcha-anchor" class="recaptcha-checkbox" role="checkbox" aria-checked="false" tabindex="0">
      <div id="cb-border" class="recaptcha-checkbox-border"></div>
      <div id="cb-check" class="recaptcha-checkbox-checkmark"></div>
    </span>
  </div>
  <iframe id="bg-blank" style="display: none;"></iframe>
  <script>
    globalThis.__patchedCalls = [];
    const origAddEventListener = Node.prototype.addEventListener;
    Node.prototype.addEventListener = function(type, listener, options) {
      globalThis.__patchedCalls.push(type);
      return origAddEventListener.call(this, type, listener, options);
    };

    const bgWin = document.getElementById('bg-blank').contentWindow;
    const botguardBlankOk = Boolean(
      bgWin &&
      bgWin.document === null &&
      typeof bgWin.Array === 'function' &&
      typeof bgWin.JSON === 'object' &&
      typeof bgWin.XMLHttpRequest === 'function' &&
      typeof bgWin.fetch === 'function' &&
      typeof bgWin.Event === 'function' &&
      typeof bgWin.CustomEvent === 'function' &&
      typeof bgWin.DOMException === 'function' &&
      typeof bgWin.MessageChannel === 'function' &&
      typeof bgWin.addEventListener === 'function'
    );

    const anchor = document.getElementById('recaptcha-anchor');
    const state = {
      hovered: false,
      active: false,
      loading: false,
      botguardBlankOk,
      internalMouseOutCancelledHover: false,
      events: [],
      lastCoords: null,
      pointerPropsOk: false,
      focusDuringClick: null,
      solvedToken: null,
      workerXhrMeta: null,
    };
    globalThis.__anchorState = state;

    anchor.addEventListener('pointerover', (e) => {
      if (!e.isPrimary || e.pointerType !== 'mouse' || e.pointerId !== 1) {
        return;
      }
      state.pointerPropsOk = e.width === 1 && e.height === 1 && e.view === window;
      if (!e.relatedTarget || !anchor.contains(e.relatedTarget)) {
        state.hovered = true;
        anchor.classList.add('recaptcha-checkbox-hover');
      }
      state.events.push('pointerover');
    });

    anchor.addEventListener('mouseover', (e) => {
      if (!e.relatedTarget || !anchor.contains(e.relatedTarget)) {
        state.hovered = true;
      }
      state.events.push('mouseover');
    });

    anchor.addEventListener('mouseout', (e) => {
      state.events.push('mouseout:' + (e.relatedTarget ? e.relatedTarget.id : 'null'));
      if (e.relatedTarget && anchor.contains(e.relatedTarget)) {
        return;
      }
      state.hovered = false;
      state.active = false;
      state.internalMouseOutCancelledHover = true;
      anchor.classList.remove('recaptcha-checkbox-hover');
    });

    anchor.addEventListener('pointerdown', (e) => {
      if (!e.isPrimary || e.button !== 0) return;
      state.events.push('pointerdown:' + e.detail + ':' + e.pressure);
    });

    anchor.addEventListener('mousedown', (e) => {
      if (e.button !== 0) return;
      state.active = true;
      state.lastCoords = {
        clientX: Math.round(e.clientX),
        clientY: Math.round(e.clientY),
        pageX: Math.round(e.pageX),
        pageY: Math.round(e.pageY),
        offsetX: Math.round(e.offsetX),
        offsetY: Math.round(e.offsetY),
        detail: e.detail,
      };
      state.events.push('mousedown:' + e.detail);
    });

    anchor.addEventListener('mouseup', (e) => {
      state.events.push('mouseup:' + e.detail);
    });

    anchor.addEventListener('click', (e) => {
      state.focusDuringClick = document.activeElement ? document.activeElement.id : null;
      state.events.push('click:' + e.detail + ':active=' + state.active + ':hover=' + state.hovered);
      if (!state.active || !state.hovered || !state.pointerPropsOk || !state.botguardBlankOk) {
        return;
      }
      state.loading = true;
      anchor.classList.add('recaptcha-checkbox-loading');
      const channel = new MessageChannel();
      channel.port1.onmessage = (msg) => {
        if (msg.data && msg.data.verified) {
          state.loading = false;
          state.solvedToken = msg.data.token;
          state.workerXhrMeta = msg.data.xhrMeta;
          anchor.classList.remove('recaptcha-checkbox-loading');
          anchor.classList.add('recaptcha-checkbox-checked');
          anchor.setAttribute('aria-checked', 'true');
          window.parent.postMessage({
            type: 'recaptcha-solved',
            token: msg.data.token,
            xhrMeta: msg.data.xhrMeta,
            activeAfterClick: document.activeElement ? document.activeElement.id : null,
            state: {
              hovered: state.hovered,
              botguardBlankOk: state.botguardBlankOk,
              internalMouseOutCancelledHover: state.internalMouseOutCancelledHover,
              lastCoords: state.lastCoords,
              focusDuringClick: state.focusDuringClick,
              patchedCount: globalThis.__patchedCalls.length,
              events: state.events,
            }
          }, '*');
        }
      };
      window.parent.frames['c-frame'].postMessage({ cmd: 'reload' }, '*', [channel.port2]);
    });
  </script>
</body>
</html>"#;

    let bframe_html = r#"<!doctype html>
<html>
<head>
<style>
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; }
  #challenge-grid { position: relative; width: 280px; height: 220px; }
  #tile-4 {
    position: absolute;
    left: 20px;
    top: 20px;
    width: 80px;
    height: 80px;
    display: block;
    background: #ccc;
  }
  #recaptcha-verify-button {
    position: absolute;
    left: 160px;
    top: 150px;
    width: 100px;
    height: 36px;
    display: block;
    background: #1a73e8;
  }
</style>
</head>
<body>
  <div id="challenge-grid">
    <div id="tile-4" tabindex="0"></div>
    <button id="recaptcha-verify-button" type="button">Verify</button>
  </div>
  <script>
    const workerCode = `
      const ch = new MessageChannel();
      ch.port1.onmessage = function(ev) {
        const msg = ev.data;
        const xhr = new XMLHttpRequest();
        const seenEvents = [];
        ['readystatechange', 'loadstart', 'error', 'load', 'loadend'].forEach(function(type) {
          xhr.addEventListener(type, function() { seenEvents.push(type + ':' + xhr.readyState); });
        });
        const surfaceOk = (
          typeof XMLHttpRequest === 'function' &&
          xhr.UNSENT === 0 &&
          xhr.OPENED === 1 &&
          xhr.HEADERS_RECEIVED === 2 &&
          xhr.LOADING === 3 &&
          xhr.DONE === 4 &&
          XMLHttpRequest.DONE === 4 &&
          XMLHttpRequest.prototype.DONE === 4 &&
          typeof xhr.overrideMimeType === 'function' &&
          Boolean(xhr.upload && typeof xhr.upload.addEventListener === 'function')
        );
        const payload = new Uint8Array([10, 4, 1, 2, 3, 4]);
        xhr.open('POST', 'https://sorry.invalid/recaptcha/api2/' + msg.op + '?k=test-key');
        xhr.setRequestHeader('Content-Type', 'application/x-protobuffer');
        xhr.overrideMimeType('text/plain');
        xhr.onloadend = function() {
          ch.port1.postMessage({
            op: msg.op,
            meta: {
              endpoint: 'https://sorry.invalid/recaptcha/api2/' + msg.op + '?k=test-key',
              readyState: xhr.readyState,
              bodyLen: payload.byteLength,
              surfaceOk: surfaceOk,
              events: seenEvents,
            },
          });
        };
        xhr.send(payload);
      };
      self.postMessage({ ready: true }, [ch.port2]);
    `;

    let workerPort = null;
    let pendingAnchorPort = null;
    let reloadMeta = null;
    let selectedTiles = [];
    globalThis.__bframeState = { workerReady: false, challengeShown: false, selectedTiles: [] };

    // Exercise >2,048 global RegExp / replaceAll matches (reCAPTCHA Enterprise script telemetry scrubber)
    // and >24 KB Blob / data: Worker + importScripts (>16 KB UrlValue::parse & >4 KB PageSource.url limits).
    const telemetrySample = ('/* ' + '12345, '.repeat(800) + ' */ var alphaBeta = "quoted"; ');
    const scrubbed = telemetrySample
      .replace(/(["'`])(?:\\\1|.)*?\1/g, '')
      .replace(/[^a-zA-Z]/g, '')
      .replaceAll('a', 'A');
    const importedLibBlob = new Blob(
      ['self.__importedLargeBundleOk = ' + JSON.stringify(scrubbed === 'vArAlphABetA') + ';\n/*' + 'x'.repeat(24000) + '*/'],
      { type: 'application/javascript' }
    );
    const importedLibUrl = URL.createObjectURL(importedLibBlob);
    const paddedWorkerCode =
      'importScripts(' + JSON.stringify(importedLibUrl) + ');\n/*' + 'w'.repeat(24000) + '*/\n' +
      workerCode.replace(
        'surfaceOk: surfaceOk,',
        'surfaceOk: Boolean(surfaceOk && self.__importedLargeBundleOk),'
      );

    const blob = new Blob([paddedWorkerCode], { type: 'application/javascript' });
    const worker = new Worker(URL.createObjectURL(blob));
    worker.onmessage = (we) => {
      if (we.data && we.data.ready && we.ports && we.ports[0]) {
        workerPort = we.ports[0];
        globalThis.__bframeState.workerReady = true;
        workerPort.onmessage = (pe) => {
          if (pe.data.op === 'reload') {
            reloadMeta = pe.data.meta;
            globalThis.__bframeState.challengeShown = true;
            window.parent.postMessage({ type: 'recaptcha-show-challenge', width: 300, height: 240 }, '*');
          } else if (pe.data.op === 'userverify' && pendingAnchorPort) {
            pendingAnchorPort.postMessage({
              verified: true,
              token: '03AFcWeA-solved-' + selectedTiles.join('_'),
              xhrMeta: { reload: reloadMeta, verify: pe.data.meta },
            });
          }
        };
      }
    };

    window.addEventListener('message', (event) => {
      if (!event.data || event.data.cmd !== 'reload' || !event.ports || !event.ports[0]) {
        return;
      }
      pendingAnchorPort = event.ports[0];
      const sendReload = () => {
        if (workerPort) {
          workerPort.postMessage({ op: 'reload' });
        } else {
          setTimeout(sendReload, 5);
        }
      };
      sendReload();
    });

    document.getElementById('tile-4').addEventListener('click', () => {
      selectedTiles.push(4);
      globalThis.__bframeState.selectedTiles = selectedTiles.slice();
    });

    document.getElementById('recaptcha-verify-button').addEventListener('click', () => {
      if (selectedTiles.length > 0 && workerPort) {
        workerPort.postMessage({ op: 'userverify' });
      }
    });
  </script>
</body>
</html>"#;

    let sorry_html = format!(
        r#"<!doctype html>
<html>
<head>
<style>
  html, body {{ margin: 0; padding: 0; }}
  .spacer-top {{ height: 350px; width: 600px; }}
  #anchor-frame {{
    display: block;
    margin-left: 180px;
    width: 304px;
    height: 78px;
    border: 3px solid #999;
    padding: 5px;
    box-sizing: content-box;
  }}
  #bframe-wrap {{
    visibility: hidden;
    opacity: 0;
    position: absolute;
    top: -10000px;
    left: 180px;
    z-index: 2000000000;
  }}
  #bframe {{
    display: block;
    width: 250px;
    height: 40px;
    border: 0;
  }}
  .spacer-bottom {{ height: 900px; width: 600px; }}
</style>
</head>
<body>
  <div class="spacer-top"></div>
  <form id="captcha-form" action="index" method="get">
    <input type="hidden" name="q" value="rust language">
    <iframe id="anchor-frame" name="a-frame" src="{ANCHOR_URL}"></iframe>
    <textarea id="g-recaptcha-response" name="g-recaptcha-response" style="display: none;"></textarea>
  </form>
  <div id="bframe-wrap">
    <iframe id="bframe" name="c-frame" src="{BFRAME_URL}"></iframe>
  </div>
  <div class="spacer-bottom"></div>
  <script>
    globalThis.__challengeVisible = false;
    globalThis.__sorryResult = null;
    window.addEventListener('message', (e) => {{
      if (e.data && e.data.type === 'recaptcha-show-challenge') {{
        const wrap = document.getElementById('bframe-wrap');
        const frame = document.getElementById('bframe');
        wrap.style.visibility = 'visible';
        wrap.style.opacity = '1';
        wrap.style.top = '360px';
        wrap.style.left = '220px';
        frame.style.width = e.data.width + 'px';
        frame.style.height = e.data.height + 'px';
        globalThis.__challengeVisible = true;
      }} else if (e.data && e.data.type === 'recaptcha-solved') {{
        e.data.topFramesWorks = (window.length === 2 && window.frames['c-frame'] != null && window.top.frames['a-frame'] != null);
        const responseField = document.getElementById('g-recaptcha-response');
        responseField.value = e.data.token;
        e.data.textareaValue = responseField.value;
        document.getElementById('bframe-wrap').style.visibility = 'hidden';
        globalThis.__sorryResult = e.data;
        document.getElementById('captcha-form').submit();
      }}
    }});
  </script>
</body>
</html>"#
    );

    let mut routes = HashMap::new();
    routes.insert(ANCHOR_URL.to_owned(), anchor_html);
    routes.insert(BFRAME_URL.to_owned(), bframe_html);
    let mock_net: Arc<dyn NetProvider> = Arc::new(StaticIframeNetProvider::new(routes));

    let shell = Arc::new(RecordingShell::default());
    let nav = Arc::new(RecordingNavigation::default());
    let wake = chuzz::net_bridge::PageWake::new(shell.clone());
    let base = url::Url::parse("https://sorry.invalid/sorry/index").expect("sorry url");
    let lifetime = blitz_dom::release::Teardown::new();
    let signal = blitz_traits::net::AbortSignal::default();

    let page_config = DocumentConfig {
        viewport: Some(Viewport::new(1000, 620, 1.0, ColorScheme::Light)),
        base_url: Some(base.to_string()),
        net_provider: Some(Arc::clone(&mock_net)),
        shell_provider: Some(shell.clone()),
        navigation_provider: Some(nav.clone()),
        ..Default::default()
    };
    let host_config = chuzz::script_host::HostInstallContext {
        net: Arc::new(chuzz::document_loader::NetProvider::new(None)),
        base: Some(base),
        deadline: Duration::from_secs(15),
        wake,
        lifetime,
        signal,
        session_backing: None,
        frame: None,
    };
    let mut sorry_page = chuzz::page_document::PageDocument::from_html(
        Arc::<str>::from(sorry_html),
        page_config,
        host_config,
    )
    .expect("construct sorry PageDocument");
    sorry_page
        .inner_mut()
        .set_net_provider(Arc::clone(&mock_net));
    sorry_page
        .inner_mut()
        .set_navigation_provider(nav.clone());

    let mut chrome = blitz_html::HtmlDocument::from_html(
        "<!doctype html><html><head><style>html,body{margin:0;padding:0}#toolbar{width:1000px;height:80px}#tab-host{width:1000px;height:620px}</style></head><body><div id='toolbar'></div><div id='tab-host'></div></body></html>",
        DocumentConfig {
            viewport: Some(Viewport::new(1000, 700, 1.0, ColorScheme::Light)),
            shell_provider: Some(shell.clone()),
            ..Default::default()
        },
    );
    let tab_host = chrome
        .inner()
        .get_element_by_id("tab-host")
        .expect("tab-host element");
    chrome
        .inner_mut()
        .set_sub_document(tab_host, Box::new(sorry_page));

    let boot_deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < boot_deadline {
        chrome.inner_mut().poll_subdocuments(None);
        let mut ready = false;
        {
            let mut chrome_inner = chrome.inner_mut();
            let sub = chrome_inner.subdoc_mut(tab_host).unwrap();
            let page = (sub as &mut dyn std::any::Any)
                .downcast_mut::<chuzz::page_document::PageDocument>()
                .unwrap();
            let subdoc_ids = page.inner().sub_document_node_ids();
            for cid in subdoc_ids {
                if let Some(csub) = page.inner_mut().subdoc_mut(cid)
                    && let Some(cpage) = (csub as &mut dyn std::any::Any)
                        .downcast_mut::<chuzz::page_document::PageDocument>()
                    && cpage.inner().current_url().as_str() == BFRAME_URL
                {
                    ready = cpage
                        .eval_json("Boolean(globalThis.__bframeState && globalThis.__bframeState.workerReady)")
                        .unwrap_or(serde_json::Value::Bool(false))
                        == serde_json::json!(true);
                }
            }
        }
        if ready {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    chrome.inner_mut().resolve(0.0);

    {
        let mut chrome_inner = chrome.inner_mut();
        let sub = chrome_inner
            .subdoc_mut(tab_host)
            .expect("mounted sorry page");
        sub.inner_mut().scroll_viewport_by(0.0, -150.0);
        assert!(
            (sub.inner().viewport_scroll().y - 150.0).abs() < 0.5,
            "expected sorry page to scroll to y=150, got {}",
            sub.inner().viewport_scroll().y
        );
    }
    chrome.inner_mut().resolve(0.0);

    // 1. Move onto `#cb-border` inside `#recaptcha-anchor` (window 202, 310 -> iframe client 14, 22).
    chrome.handle_ui_event(UiEvent::PointerMove(window_pointer_event(
        202.0,
        310.0,
        MouseEventButton::Main,
        MouseEventButtons::None,
    )));
    // 2. Move across to sibling child `#cb-check` inside `#recaptcha-anchor` (window 210, 318 -> iframe client 22, 30).
    chrome.handle_ui_event(UiEvent::PointerMove(window_pointer_event(
        210.0,
        318.0,
        MouseEventButton::Main,
        MouseEventButtons::None,
    )));
    // 3. Click `#cb-check` ("I'm not a robot").
    chrome.handle_ui_event(UiEvent::PointerDown(window_pointer_event(
        210.0,
        318.0,
        MouseEventButton::Main,
        MouseEventButtons::Primary,
    )));
    chrome.handle_ui_event(UiEvent::PointerUp(window_pointer_event(
        210.0,
        318.0,
        MouseEventButton::Main,
        MouseEventButtons::None,
    )));

    // 4. Wait for parked Dedicated Worker's `XMLHttpRequest` POST `/recaptcha/api2/reload`
    // to succeed and unhide/resize the `bframe` challenge popup.
    let challenge_deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut challenge_visible = false;
    while std::time::Instant::now() < challenge_deadline {
        chrome.inner_mut().poll_subdocuments(None);
        {
            let mut chrome_inner = chrome.inner_mut();
            let sub = chrome_inner.subdoc_mut(tab_host).unwrap();
            if let Some(page) =
                (sub as &mut dyn std::any::Any).downcast_mut::<chuzz::page_document::PageDocument>()
            {
                challenge_visible = page
                    .eval_json("Boolean(globalThis.__challengeVisible)")
                    .unwrap_or(serde_json::Value::Bool(false))
                    == serde_json::json!(true);
            }
        }
        if challenge_visible {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !challenge_visible {
        let mut chrome_inner = chrome.inner_mut();
        let sub = chrome_inner.subdoc_mut(tab_host).unwrap();
        let page = (sub as &mut dyn std::any::Any)
            .downcast_mut::<chuzz::page_document::PageDocument>()
            .unwrap();
        let sorry_diag = page.diagnostic_batch(0, 0, 64);
        let subdoc_ids = page.inner().sub_document_node_ids();
        let mut child_states = Vec::new();
        for cid in subdoc_ids {
            if let Some(csub) = page.inner_mut().subdoc_mut(cid)
                && let Some(cpage) = (csub as &mut dyn std::any::Any)
                    .downcast_mut::<chuzz::page_document::PageDocument>()
            {
                let url = cpage.inner().current_url();
                let diag = cpage.diagnostic_batch(0, 0, 64);
                let st = cpage
                    .eval_json("globalThis.__anchorState || globalThis.__bframeState || null");
                child_states.push(format!("url={url} state={st:?} diag={diag:?}"));
            }
        }
        panic!(
            "challenge_visible false! sorry_diag={sorry_diag:?}; children={child_states:#?}"
        );
    }

    chrome.inner_mut().resolve(0.0);

    // 5. Click `#tile-4` inside the dynamically unhidden & resized `bframe` popup!
    chrome.handle_ui_event(UiEvent::PointerMove(window_pointer_event(
        260.0,
        330.0,
        MouseEventButton::Main,
        MouseEventButtons::None,
    )));
    chrome.handle_ui_event(UiEvent::PointerDown(window_pointer_event(
        260.0,
        330.0,
        MouseEventButton::Main,
        MouseEventButtons::Primary,
    )));
    chrome.handle_ui_event(UiEvent::PointerUp(window_pointer_event(
        260.0,
        330.0,
        MouseEventButton::Main,
        MouseEventButtons::None,
    )));

    // 6. Click `#recaptcha-verify-button` inside `bframe`!
    chrome.handle_ui_event(UiEvent::PointerMove(window_pointer_event(
        410.0,
        455.0,
        MouseEventButton::Main,
        MouseEventButtons::None,
    )));
    chrome.handle_ui_event(UiEvent::PointerDown(window_pointer_event(
        410.0,
        455.0,
        MouseEventButton::Main,
        MouseEventButtons::Primary,
    )));
    chrome.handle_ui_event(UiEvent::PointerUp(window_pointer_event(
        410.0,
        455.0,
        MouseEventButton::Main,
        MouseEventButtons::None,
    )));

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut solved = serde_json::Value::Null;
    while std::time::Instant::now() < deadline {
        chrome.inner_mut().poll_subdocuments(None);
        let mut chrome_inner = chrome.inner_mut();
        let sub = chrome_inner
            .subdoc_mut(tab_host)
            .expect("mounted sorry page");
        if let Some(page) =
            (sub as &mut dyn std::any::Any).downcast_mut::<chuzz::page_document::PageDocument>()
        {
            solved = page
                .eval_json("globalThis.__sorryResult")
                .expect("read __sorryResult");
        }
        drop(chrome_inner);
        if !solved.is_null() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    assert!(
        *shell.redraws.lock().unwrap() > 0,
        "expected PageWake fallback to request redraws"
    );

    if solved.is_null() {
        let mut chrome_inner = chrome.inner_mut();
        let sub = chrome_inner
            .subdoc_mut(tab_host)
            .expect("mounted sorry page");
        let page = (sub as &mut dyn std::any::Any)
            .downcast_mut::<chuzz::page_document::PageDocument>()
            .unwrap();
        let sorry_diag = page.diagnostic_batch(0, 0, 64);
        let subdoc_ids = page.inner().sub_document_node_ids();
        let mut child_states = Vec::new();
        for cid in subdoc_ids {
            if let Some(csub) = page.inner_mut().subdoc_mut(cid)
                && let Some(cpage) = (csub as &mut dyn std::any::Any)
                    .downcast_mut::<chuzz::page_document::PageDocument>()
            {
                let url = cpage.inner().current_url();
                let diag = cpage.diagnostic_batch(0, 0, 64);
                let st = cpage
                    .eval_json("globalThis.__anchorState || globalThis.__bframeState || null");
                child_states.push(format!("url={url} state={st:?} diag={diag:?}"));
            }
        }
        panic!(
            "reCAPTCHA full challenge + Worker XHR + form submit flow did not complete; sorry_diag={sorry_diag:?}; children={child_states:#?}"
        );
    }

    assert_eq!(solved["token"], serde_json::json!("03AFcWeA-solved-4"));
    assert_eq!(
        solved["textareaValue"],
        serde_json::json!("03AFcWeA-solved-4"),
        "expected hidden <textarea id='g-recaptcha-response'> .value to hold token: {solved}"
    );
    assert_eq!(
        solved["state"]["botguardBlankOk"],
        serde_json::json!(true),
        "expected BotGuard blank iframe contentWindow built-ins to be complete: {solved}"
    );
    assert_eq!(
        solved["xhrMeta"]["reload"]["readyState"],
        serde_json::json!(4),
        "expected Worker XHR POST /reload to complete through native __chuzzNetAsync to DONE (4): {solved}"
    );
    assert_eq!(
        solved["xhrMeta"]["reload"]["bodyLen"],
        serde_json::json!(6),
        "expected Worker XHR Uint8Array protobuf payload: {solved}"
    );
    assert_eq!(
        solved["xhrMeta"]["reload"]["surfaceOk"],
        serde_json::json!(true),
        "expected Worker XHR prototype DONE/overrideMimeType/upload surface: {solved}"
    );
    assert_eq!(
        solved["xhrMeta"]["verify"]["readyState"],
        serde_json::json!(4),
        "expected second Worker XHR POST /userverify after challenge tile + Verify click to complete: {solved}"
    );

    let submitted = nav.submitted_urls.lock().unwrap().clone();
    assert_eq!(
        submitted,
        vec![
            "https://sorry.invalid/sorry/index?q=rust+language&g-recaptcha-response=03AFcWeA-solved-4"
                .to_owned()
        ],
        "expected #captcha-form.submit() to serialize hidden g-recaptcha-response textarea into navigation"
    );
}
