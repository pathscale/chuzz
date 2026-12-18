use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteAdapter {
    pub name: &'static str,
    pub url: &'static str,
    pub signed_out_hosts: &'static [&'static str],
    pub sign_in_selectors: &'static [&'static str],
    /// Selectors for a signed-in account control (positive evidence).
    pub account_selectors: &'static [&'static str],
    /// An aria-label containing one of these, followed by ':', '(' or '-' and a
    /// non-empty name or email, counts as account evidence.
    pub account_label_prefixes: &'static [&'static str],
    pub editor_selectors: &'static [&'static str],
    pub send_selectors: &'static [&'static str],
    pub response_selectors: &'static [&'static str],
    pub busy_selectors: &'static [&'static str],
}

pub static GEMINI_ADAPTER: SiteAdapter = SiteAdapter {
    name: "gemini",
    url: "https://gemini.google.com/app",
    signed_out_hosts: &["accounts.google.com"],
    sign_in_selectors: &[
        "a[aria-label*='Sign in' i]",
        "button[aria-label*='Sign in' i]",
        "a[href*='accounts.google.com/ServiceLogin']",
    ],
    account_selectors: &["a[href*='accounts.google.com/SignOutOptions']"],
    account_label_prefixes: &["Google Account"],
    editor_selectors: &[
        "div[role='textbox'][aria-label*='prompt' i]",
        "div[role='textbox'][aria-label*='Gemini' i]",
        "textarea[aria-label*='prompt' i]",
        "[role='textbox'][contenteditable='true']",
        "rich-textarea [contenteditable='true']",
        "div.ql-editor[contenteditable='true']",
    ],
    send_selectors: &[
        "button[aria-label*='Send message' i]",
        "button[aria-label='Send']",
        "button[aria-label*='Submit' i]",
        "button.send-button",
    ],
    response_selectors: &[
        "[data-message-author-role='model']",
        "message-content",
        "model-response",
        ".model-response-text",
    ],
    busy_selectors: &[
        "button[aria-label*='Stop response' i]",
        "button[aria-label*='Stop generating' i]",
        "[aria-busy='true']",
    ],
};

static ADAPTERS: &[&SiteAdapter] = &[&GEMINI_ADAPTER];

pub fn find_adapter(name: &str) -> Option<&'static SiteAdapter> {
    ADAPTERS
        .iter()
        .copied()
        .find(|adapter| adapter.name.eq_ignore_ascii_case(name))
}

pub fn known_adapter_names() -> Vec<&'static str> {
    ADAPTERS.iter().map(|adapter| adapter.name).collect()
}
