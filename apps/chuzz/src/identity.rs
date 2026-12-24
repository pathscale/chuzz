//! What Chuzz tells a server it is.
//!
//! A server decides what to send from the `User-Agent`, and the engine's
//! default is a 2020 Firefox on Linux. Measured across a 104-site corpus, **23
//! sites answer that with an HTTP error and no page at all** — 403 mostly, with
//! 401, 429, 406, 404 and 400 among them. That is not a rendering fault and no
//! amount of engine work fixes it: the page was never sent.
//!
//! There is no Brave identity here, and that is not an omission. Brave sends
//! Chrome's `User-Agent` verbatim so that it cannot be singled out by it, and
//! distinguishes itself in-page through `navigator.brave` rather than on the
//! wire. A separate string would be a Brave no real Brave ever sends.

use std::fmt;

/// Which browser Chuzz presents itself as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Identity {
    /// Chuzz, honestly. Available from Settings for compatibility diagnosis.
    Chuzz,
    /// A current Chrome on macOS, which is byte for byte what Brave sends.
    #[default]
    Chrome,
}

/// The Chrome release this pretends to be when asked to.
///
/// A version far enough behind is itself a signal, so this needs moving
/// occasionally. One constant, on purpose.
const CHROME_VERSION: &str = "151.0.0.0";

impl Identity {
    /// Read the identity from `CHUZZ_USER_AGENT`.
    ///
    /// `chuzz` and `chrome` name the presets; `brave` is accepted and means
    /// `chrome`, because that is what Brave sends. Anything else is taken as a
    /// literal `User-Agent`, so a corpus run can reproduce one specific client
    /// without a code change.
    pub fn from_env() -> (Self, Option<String>) {
        match std::env::var("CHUZZ_USER_AGENT").ok() {
            None => (Self::Chrome, None),
            Some(value) => match value.trim().to_ascii_lowercase().as_str() {
                "" | "chuzz" => (Self::Chuzz, None),
                "chrome" | "brave" => (Self::Chrome, None),
                _ => (Self::Chuzz, Some(value)),
            },
        }
    }

    /// The `User-Agent` this identity sends.
    pub fn user_agent(self) -> String {
        let os_token = host_ua_os_token();
        match self {
            Self::Chuzz => format!(
                "Mozilla/5.0 ({os_token}) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chuzz/{} Safari/537.36",
                env!("CARGO_PKG_VERSION")
            ),
            Self::Chrome => format!(
                "Mozilla/5.0 ({os_token}) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/{CHROME_VERSION} Safari/537.36"
            ),
        }
    }
}

const fn host_ua_os_token() -> &'static str {
    if cfg!(target_os = "macos") {
        "Macintosh; Intel Mac OS X 10_15_7"
    } else if cfg!(target_os = "windows") {
        "Windows NT 10.0; Win64; x64"
    } else {
        "X11; Linux x86_64"
    }
}

/// Coherent JavaScript `Navigator` and UA Client Hints metadata derived from
/// the active wire `User-Agent` and `Accept-Language` configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigatorProfile {
    pub user_agent: String,
    pub app_version: String,
    pub vendor: &'static str,
    pub platform: &'static str,
    pub ua_platform: &'static str,
    pub platform_version: &'static str,
    pub architecture: &'static str,
    pub bitness: &'static str,
    pub language: String,
    pub languages: Vec<String>,
    pub hardware_concurrency: usize,
    pub brands: Vec<(String, String)>,
    pub full_version_list: Vec<(String, String)>,
    pub ua_full_version: String,
}

impl NavigatorProfile {
    pub fn from_user_agent(user_agent: &str) -> Self {
        let app_version = user_agent
            .strip_prefix("Mozilla/")
            .unwrap_or(user_agent)
            .to_owned();
        let (platform, ua_platform, platform_version) = infer_platform_tokens(user_agent);
        let architecture = if cfg!(any(target_arch = "aarch64", target_arch = "arm")) {
            "arm"
        } else {
            "x86"
        };
        let bitness = if cfg!(target_pointer_width = "32") {
            "32"
        } else {
            "64"
        };
        let preferred = crate::languages::preferred_languages();
        let languages: Vec<String> = if preferred.is_empty() {
            vec![String::from("en-US"), String::from("en")]
        } else {
            preferred.to_vec()
        };
        let language = languages
            .first()
            .cloned()
            .unwrap_or_else(|| String::from("en-US"));
        let hardware_concurrency =
            std::thread::available_parallelism().map_or(1, |count| count.get());

        let (vendor, brands, full_version_list, ua_full_version) =
            if let Some((major, full)) = product_version(user_agent, "Chrome/") {
                (
                    "Google Inc.",
                    vec![
                        (String::from("Chromium"), major.to_owned()),
                        (String::from("Not-A.Brand"), String::from("99")),
                    ],
                    vec![
                        (String::from("Chromium"), full.to_owned()),
                        (String::from("Not-A.Brand"), String::from("99.0.0.0")),
                    ],
                    full.to_owned(),
                )
            } else if let Some((major, full)) = product_version(user_agent, "Chuzz/") {
                (
                    "",
                    vec![
                        (String::from("Chuzz"), major.to_owned()),
                        (String::from("Not-A.Brand"), String::from("99")),
                    ],
                    vec![
                        (String::from("Chuzz"), full.to_owned()),
                        (String::from("Not-A.Brand"), String::from("99.0.0.0")),
                    ],
                    full.to_owned(),
                )
            } else {
                let version = env!("CARGO_PKG_VERSION");
                let major = version.split('.').next().unwrap_or("0");
                (
                    "",
                    vec![(String::from("Not-A.Brand"), String::from("99"))],
                    vec![(String::from("Not-A.Brand"), String::from("99.0.0.0"))],
                    major.to_owned(),
                )
            };

        Self {
            user_agent: user_agent.to_owned(),
            app_version,
            vendor,
            platform,
            ua_platform,
            platform_version,
            architecture,
            bitness,
            language,
            languages,
            hardware_concurrency,
            brands,
            full_version_list,
            ua_full_version,
        }
    }
}

fn infer_platform_tokens(user_agent: &str) -> (&'static str, &'static str, &'static str) {
    if user_agent.contains("Windows") {
        ("Win32", "Windows", "15.0.0")
    } else if user_agent.contains("Macintosh") || user_agent.contains("Mac OS X") {
        ("MacIntel", "macOS", "15.0.0")
    } else if user_agent.contains("Linux") || user_agent.contains("X11") {
        ("Linux x86_64", "Linux", "6.8.0")
    } else if cfg!(target_os = "macos") {
        ("MacIntel", "macOS", "15.0.0")
    } else if cfg!(target_os = "windows") {
        ("Win32", "Windows", "15.0.0")
    } else {
        ("Linux x86_64", "Linux", "6.8.0")
    }
}

fn product_version<'a>(user_agent: &'a str, prefix: &str) -> Option<(&'a str, &'a str)> {
    let tail = user_agent.split(prefix).nth(1)?;
    let full = tail.split_whitespace().next()?;
    let major = full.split('.').next()?;
    (!major.is_empty() && major.bytes().all(|byte| byte.is_ascii_digit())).then_some((major, full))
}

impl fmt::Display for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Chuzz => f.write_str("chuzz"),
            Self::Chrome => f.write_str("chrome"),
        }
    }
}

/// The `User-Agent` to send, honouring `CHUZZ_USER_AGENT`.
pub fn user_agent_from_env() -> String {
    match Identity::from_env() {
        (_, Some(literal)) => literal,
        (identity, None) => identity.user_agent(),
    }
}

/// Whether an environment override owns the identity for this process.
///
/// Corpus and compatibility runs use the override to reproduce a specific
/// client. Settings must report that it is locked instead of displaying a
/// switch whose click cannot affect those requests.
pub fn environment_override_is_set() -> bool {
    std::env::var_os("CHUZZ_USER_AGENT").is_some()
}

/// Resolve the ordinary Settings choice while preserving the environment
/// override used by corpus runs.
pub fn user_agent_for_spoofing(spoofing: bool) -> String {
    if environment_override_is_set() {
        user_agent_from_env()
    } else if spoofing {
        Identity::Chrome.user_agent()
    } else {
        Identity::Chuzz.user_agent()
    }
}

/// What a request is for, which decides the fetch metadata Chromium attaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind<'a> {
    /// A top-level navigation. `initiator` is the page it came from, if any.
    Navigate { initiator: Option<&'a url::Url> },
    /// A page `fetch()` or `XMLHttpRequest`.
    Fetch { initiator: Option<&'a url::Url> },
    /// An engine subresource. `destination` is the Fetch destination token;
    /// `initiator` is the document that requested it.
    Subresource {
        destination: &'static str,
        initiator: Option<&'a url::Url>,
    },
}

/// The Chrome major version a `User-Agent` claims, when it claims one.
fn chrome_major(user_agent: &str) -> Option<&str> {
    product_version(user_agent, "Chrome/").map(|(major, _)| major)
}

/// `same-origin`, `same-site` or `cross-site`, by registrable domain.
pub(crate) fn fetch_site(initiator: &url::Url, target: &url::Url) -> &'static str {
    if initiator.origin() == target.origin() {
        return "same-origin";
    }
    let site = |url: &url::Url| {
        let host = url.host_str()?.to_ascii_lowercase();
        let domain = psl::domain(host.as_bytes())
            .map(|domain| domain.as_bytes().to_vec())
            .unwrap_or_else(|| host.into_bytes());
        Some((url.scheme().to_owned(), domain))
    };
    match (site(initiator), site(target)) {
        (Some(a), Some(b)) if a == b => "same-site",
        _ => "cross-site",
    }
}

/// Add the headers Chromium sends for `kind` when the `User-Agent` is
/// Chrome-family: the low-entropy client hints, and fetch metadata for
/// navigations, page fetches and engine subresources. Servers that see a Chrome
/// `User-Agent` without them answer 400 or a challenge (measured on Facebook).
/// Only secure URLs get them, as in Chromium. The brand list is plain Chromium's,
/// so the browser claims the family, not Google's product. Headers already
/// present are kept.
pub fn stamp_request_headers(
    headers: &mut blitz_traits::net::http::HeaderMap,
    user_agent: &str,
    url: &url::Url,
    kind: RequestKind<'_>,
) {
    use blitz_traits::net::http::{HeaderName, HeaderValue};

    let Some(major) = chrome_major(user_agent) else {
        return;
    };
    let secure = url.scheme() == "https"
        || matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !secure {
        return;
    }
    let (_, ua_platform, _) = infer_platform_tokens(user_agent);
    let mut set = |name: &'static str, value: String| {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers
                .entry(HeaderName::from_static(name))
                .or_insert(value);
        }
    };
    set(
        "sec-ch-ua",
        format!("\"Chromium\";v=\"{major}\", \"Not-A.Brand\";v=\"99\""),
    );
    set("sec-ch-ua-mobile", "?0".to_owned());
    set("sec-ch-ua-platform", format!("\"{ua_platform}\""));
    match kind {
        RequestKind::Navigate { initiator } => {
            set(
                "accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,\
                 image/webp,image/apng,*/*;q=0.8"
                    .to_owned(),
            );
            set("upgrade-insecure-requests", "1".to_owned());
            let site = initiator.map_or("none", |initiator| fetch_site(initiator, url));
            set("sec-fetch-site", site.to_owned());
            set("sec-fetch-mode", "navigate".to_owned());
            set("sec-fetch-user", "?1".to_owned());
            set("sec-fetch-dest", "document".to_owned());
            set("priority", "u=0, i".to_owned());
        }
        RequestKind::Fetch { initiator } => {
            let site = initiator.map_or("none", |initiator| fetch_site(initiator, url));
            set("sec-fetch-site", site.to_owned());
            set("sec-fetch-mode", "cors".to_owned());
            set("accept", "*/*".to_owned());
            set("sec-fetch-dest", "empty".to_owned());
            set("priority", "u=1, i".to_owned());
        }
        RequestKind::Subresource {
            destination,
            initiator,
        } => {
            let site = initiator.map_or("none", |initiator| fetch_site(initiator, url));
            set("sec-fetch-site", site.to_owned());
            let mode = match destination {
                "iframe" => "navigate",
                "empty" => "cors",
                _ => "no-cors",
            };
            set("sec-fetch-mode", mode.to_owned());
            set("sec-fetch-dest", destination.to_owned());
            if destination == "iframe" {
                set("upgrade-insecure-requests", "1".to_owned());
            }
            match destination {
                "image" => set(
                    "accept",
                    "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8".to_owned(),
                ),
                "style" => set("accept", "text/css,*/*;q=0.1".to_owned()),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ordinary browsing defaults to the current Chrome-compatible identity.
    #[test]
    fn the_default_identity_is_chrome() {
        assert_eq!(Identity::default(), Identity::Chrome);
        assert!(Identity::default().user_agent().contains("Chrome/"));
    }

    /// Asking for Brave gets Chrome's string, because that is what Brave sends.
    #[test]
    fn brave_and_chrome_are_the_same_string() {
        assert!(Identity::Chrome.user_agent().contains("Chrome/"));
        assert!(!Identity::Chrome.user_agent().contains("Brave"));
    }

    /// Every identity is shaped like a browser a server will recognise.
    #[test]
    fn every_identity_looks_like_a_browser() {
        for identity in [Identity::Chuzz, Identity::Chrome] {
            let agent = identity.user_agent();
            assert!(agent.starts_with("Mozilla/5.0 "), "{identity}: {agent}");
            assert!(!agent.contains('\n'), "a header value cannot wrap");
        }
    }

    /// The two identities are actually different, so selecting one means
    /// something. A refactor that collapsed them would otherwise pass silently.
    #[test]
    fn the_identities_differ() {
        assert_ne!(Identity::Chuzz.user_agent(), Identity::Chrome.user_agent());
    }
}
