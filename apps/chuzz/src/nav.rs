//! Address-bar policy: deciding what a typed string means.
//!
//! The browser, not the engine, owns this. A string is a URL if it parses as
//! one, a bare hostname if it looks like a domain, and nothing otherwise.

use blitz_traits::net::{Request, Url};

/// Where a capture goes when the command line names no URL.
///
/// The home button it was written for is gone: the window's history controls
/// are keyboard actions now. Only `--capture` still needs a default, so this
/// follows that feature rather than standing on its own.
#[cfg(feature = "capture")]
pub const HOME_URL: &str = "https://24x.ai/";

/// Page opened by a new tab: nothing at all.
///
/// A new tab should cost nothing until it is asked for something. Pointing it
/// at the home page instead means every new tab fetches a site, runs its
/// scripts, and decodes its images before the address bar has been touched.
/// `document_loader` answers the `about` scheme from a constant, without a
/// request.
pub const NEW_TAB_URL: &str = "about:blank";

/// Turn whatever the user typed into a request.
///
/// Returns `None` for anything that is not a URL or a bare hostname. The
/// toolbar treats that as "do nothing".
pub(crate) fn browser_request(url: Url) -> Request {
    let policy = std::sync::Arc::new(blitz_traits::net::ResourcePolicy::default());
    let initiator = policy.browser(url.clone());
    Request::get(url).initiator(initiator)
}

pub fn request_from_input(input: &str) -> Option<Request> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }

    if let Ok(url) = Url::parse(input)
        && url.scheme() != "localhost"
    {
        return Some(browser_request(url));
    }

    if looks_like_hostname(input)
        && let Ok(url) = Url::parse(&format!("https://{input}"))
    {
        return Some(browser_request(url));
    }

    // No search fallback for strict CLI / file-path callers.
    None
}

/// Address bar input: URL, bare hostname, or else a Google search query.
pub fn request_from_address_bar(input: &str) -> Option<Request> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(request) = request_from_input(trimmed) {
        return Some(request);
    }
    let url = Url::parse_with_params("https://www.google.com/search", [("q", trimmed)]).ok()?;
    Some(browser_request(url))
}

/// A dotted, space-free token is treated as a host rather than a query.
///
/// `localhost` and `localhost:3000` are special-cased because developers type
/// them constantly and they carry no dot.
fn looks_like_hostname(input: &str) -> bool {
    if input.contains(char::is_whitespace) {
        return false;
    }
    if input == "localhost" || input.starts_with("localhost:") || input.starts_with("localhost/") {
        return true;
    }
    let host = input
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(input)
        .split(':')
        .next()
        .unwrap_or(input);
    // A trailing dot ("foo.") or a leading dot (".foo") is a typo, not a host.
    host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
}

/// Text shown in the tab strip and the window title.
pub fn display_title(title: &str, url: &Url) -> String {
    if title.trim().is_empty() {
        url.as_str().to_string()
    } else {
        title.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(input: &str) -> String {
        request_from_input(input).unwrap().url.to_string()
    }

    /// `document_loader` answers the `about` scheme from a constant instead of
    /// fetching. A new tab pointed anywhere else costs a request before it has
    /// been asked for anything.
    #[test]
    fn a_new_tab_costs_no_request() {
        let url = Url::parse(NEW_TAB_URL).unwrap();
        assert_eq!(url.scheme(), "about");
    }

    #[test]
    fn blank_input_is_not_a_navigation() {
        assert!(request_from_input("").is_none());
        assert!(request_from_input("   \t ").is_none());
    }

    #[test]
    fn an_explicit_scheme_is_preserved() {
        assert_eq!(target("http://example.com/a"), "http://example.com/a");
        assert_eq!(target("https://example.com/a"), "https://example.com/a");
    }

    #[test]
    fn a_bare_hostname_gets_https() {
        assert_eq!(target("example.com"), "https://example.com/");
        assert_eq!(
            target("example.com/path?q=1"),
            "https://example.com/path?q=1"
        );
    }

    #[test]
    fn localhost_is_treated_as_a_host_despite_having_no_dot() {
        assert_eq!(target("localhost:3000"), "https://localhost:3000/");
        assert_eq!(target("localhost"), "https://localhost/");
    }

    #[test]
    fn prose_is_not_a_navigation() {
        assert!(request_from_input("how tall is the eiffel tower").is_none());
    }

    #[test]
    fn a_dotted_phrase_with_spaces_is_not_a_host() {
        assert!(request_from_input("what is rust.lang about").is_none());
    }

    #[test]
    fn a_trailing_dot_is_a_typo_and_goes_nowhere() {
        assert!(request_from_input("example.").is_none());
    }

    #[test]
    fn an_untitled_page_falls_back_to_its_url() {
        let url = Url::parse("https://example.com/a").unwrap();
        assert_eq!(display_title("", &url), "https://example.com/a");
        assert_eq!(display_title("   ", &url), "https://example.com/a");
        assert_eq!(display_title("Example", &url), "Example");
    }
}
