//! Site plugins for `chuzz-agent`.
//!
//! A plugin tells the agent how to drive one chat site through the chuzz
//! browser: where it lives, how to tell signed in from signed out, where the
//! composer, send control and replies are, and the few behaviors that differ
//! between sites. The agent owns every flow (sign-in checks, new chats, modes,
//! attachments, sending, waiting for the reply); a plugin supplies data
//! ([`SiteAdapter`]) and optional hooks ([`SiteHooks`]).
//!
//! A plugin crate exports one `static` [`SiteAdapter`]; the agent lists the
//! plugins it ships in its registry.

/// One site: its selectors and its hooks.
///
/// Selector lists are tried in order; the first match wins unless a field says
/// otherwise. Selectors are CSS, matched with `querySelector` in the page.
#[derive(Clone, Copy)]
pub struct SiteAdapter {
    /// The site's name on the command line (`chuzz-agent <name> ...`).
    pub name: &'static str,
    /// The app page, which is also its new-chat page.
    pub url: &'static str,
    /// Where `login` starts a new session: the site's sign-in page, returning to `url`.
    pub sign_in_url: &'static str,
    /// Hosts that mean the session is signed out when the page lands there.
    pub signed_out_hosts: &'static [&'static str],
    pub sign_in_selectors: &'static [&'static str],
    /// Visible text of a sign-in link or button that has no label or href to match.
    pub sign_in_names: &'static [&'static str],
    /// Selectors for a signed-in account control (positive evidence).
    pub account_selectors: &'static [&'static str],
    /// An aria-label containing one of these, followed by ':', '(' or '-' and a
    /// non-empty name or email, counts as account evidence.
    pub account_label_prefixes: &'static [&'static str],
    /// The prompt box.
    pub editor_selectors: &'static [&'static str],
    /// The composer's file upload input; the first match takes attachments.
    pub upload_input_selectors: &'static [&'static str],
    /// The app's own New chat control: switches conversation in the page,
    /// without a reload.
    pub new_chat_selectors: &'static [&'static str],
    /// Dialog buttons that confirm leaving the current conversation, matched
    /// by these selectors and the button text in `new_chat_confirm_names`.
    pub new_chat_confirm_selectors: &'static [&'static str],
    pub new_chat_confirm_names: &'static [&'static str],
    /// The send control; the first enabled match is clicked.
    pub send_selectors: &'static [&'static str],
    /// Accessible names of the send control, for the semantic-tree fallback.
    pub send_names: &'static [&'static str],
    /// Accessible names of the composer's mode toggles (`ask --mode`).
    pub mode_names: &'static [&'static str],
    /// One element per model reply. Counted before sending to spot the new one.
    pub response_selectors: &'static [&'static str],
    /// The reply body inside a response element; the element itself if none match.
    pub response_text_selectors: &'static [&'static str],
    /// Page decoration inside a reply (code block labels and buttons); left
    /// out of the reply text.
    pub response_chrome_selectors: &'static [&'static str],
    /// Document-wide signs that a reply is still being generated.
    pub busy_selectors: &'static [&'static str],
    /// Signs of generation checked only inside the newest response.
    pub response_busy_selectors: &'static [&'static str],
    /// Behavior that differs between sites.
    pub hooks: &'static dyn SiteHooks,
}

/// The behaviors a site may change. Every hook has the default most sites
/// want, so a plugin overrides only what its site does differently.
pub trait SiteHooks: Sync {
    /// Whether `href` is the site's new-chat page rather than a conversation.
    /// Default: the address without query, fragment or trailing slash equals
    /// the adapter's `url`.
    fn is_new_chat_page(&self, adapter: &SiteAdapter, href: &str) -> bool {
        let page = href.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
        page == adapter.url.trim_end_matches('/')
    }

    /// The text the composer shows for an attached file once it is ready, which
    /// the agent waits for before sending. Default: the file name.
    fn attachment_label(&self, file_name: &str) -> String {
        file_name.to_owned()
    }

    /// The reply as the agent prints it, from the text read off the page.
    /// Default: unchanged.
    fn clean_reply(&self, text: String) -> String {
        text
    }
}

/// Hooks for a site with no differences from the defaults.
pub struct DefaultHooks;

impl SiteHooks for DefaultHooks {}

/// The plugins one build ships, looked up by name.
pub struct SiteRegistry(pub &'static [&'static SiteAdapter]);

impl SiteRegistry {
    pub fn find(&self, name: &str) -> Option<&'static SiteAdapter> {
        self.0.iter().copied().find(|adapter| adapter.name.eq_ignore_ascii_case(name))
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.0.iter().map(|adapter| adapter.name).collect()
    }
}
