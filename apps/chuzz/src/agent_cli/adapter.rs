use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteAdapter {
    pub name: &'static str,
    pub url: &'static str,
    /// Where `login` starts a new session: the site's sign-in page, returning to `url`.
    pub sign_in_url: &'static str,
    pub signed_out_hosts: &'static [&'static str],
    pub sign_in_selectors: &'static [&'static str],
    /// Visible text of a sign-in link or button that has no label or href to match.
    pub sign_in_names: &'static [&'static str],
    /// Selectors for a signed-in account control (positive evidence).
    pub account_selectors: &'static [&'static str],
    /// An aria-label containing one of these, followed by ':', '(' or '-' and a
    /// non-empty name or email, counts as account evidence.
    pub account_label_prefixes: &'static [&'static str],
    /// The prompt box (a contenteditable rich text editor on Gemini).
    pub editor_selectors: &'static [&'static str],
    /// The composer's file upload input; the first match takes attachments.
    pub upload_input_selectors: &'static [&'static str],
    /// The app's own New chat control: switches conversation in the page,
    /// without a reload.
    pub new_chat_selectors: &'static [&'static str],
    /// Dialog buttons that confirm leaving the current conversation (Gemini
    /// asks when History is off), matched by these selectors and button text.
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
}

pub static GEMINI_ADAPTER: SiteAdapter = SiteAdapter {
    name: "gemini",
    url: "https://gemini.google.com/app",
    sign_in_url: "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fgemini.google.com%2Fapp",
    signed_out_hosts: &["accounts.google.com"],
    sign_in_selectors: &[
        "a[aria-label*='Sign in' i]",
        "button[aria-label*='Sign in' i]",
        "a[href*='accounts.google.com/ServiceLogin']",
    ],
    sign_in_names: &["Sign in"],
    account_selectors: &["a[href*='accounts.google.com/SignOutOptions']"],
    account_label_prefixes: &["Google Account"],
    new_chat_selectors: &["a[aria-label='New chat' i]", "a[href='/app']"],
    new_chat_confirm_selectors: &["mat-dialog-actions button", "[role='dialog'] button"],
    new_chat_confirm_names: &["New chat"],
    upload_input_selectors: &[
        "simplified-input-menu input[type='file']",
        "uploader input[type='file']",
        "input[type='file']",
    ],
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
    send_names: &["Send message", "Send", "Submit"],
    mode_names: &["Chat", "Task"],
    response_selectors: &[
        "model-response",
        "[data-message-author-role='model']",
        ".model-response-text",
    ],
    response_text_selectors: &["message-content", ".markdown", ".model-response-text"],
    response_chrome_selectors: &[".code-block-decoration"],
    busy_selectors: &[
        "button[aria-label*='Stop response' i]",
        "button[aria-label*='Stop generating' i]",
    ],
    response_busy_selectors: &["[aria-busy='true']"],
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
