//! The `gemini` site plugin for `chuzz-agent`: https://gemini.google.com/app.
//!
//! What the agent relies on, as the site behaves today:
//! - The prompt box is a contenteditable rich text editor (`rich-textarea`).
//! - The composer has Chat and Task mode toggles; an existing conversation
//!   shows none, so a requested mode opens a new chat first.
//! - New chat is an Angular router link that switches conversation in place.
//!   With History off the site asks to confirm with a dialog whose button is
//!   also labeled New chat.
//! - An attached file shows as a chip with the name minus its extension.
//! - Code blocks in replies carry a label (the language) with Download and
//!   Copy buttons, which are page decoration rather than reply text.
//! - Task mode keeps an empty placeholder body in the reply while it works.

use chuzz_site::{SiteAdapter, SiteHooks};

struct GeminiHooks;

impl SiteHooks for GeminiHooks {
    fn attachment_label(&self, file_name: &str) -> String {
        match file_name.rsplit_once('.') {
            Some((stem, _)) if !stem.is_empty() => stem.to_owned(),
            _ => file_name.to_owned(),
        }
    }
}

pub static GEMINI: SiteAdapter = SiteAdapter {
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
    editor_selectors: &[
        "div[role='textbox'][aria-label*='prompt' i]",
        "div[role='textbox'][aria-label*='Gemini' i]",
        "textarea[aria-label*='prompt' i]",
        "[role='textbox'][contenteditable='true']",
        "rich-textarea [contenteditable='true']",
        "div.ql-editor[contenteditable='true']",
    ],
    upload_input_selectors: &[
        "simplified-input-menu input[type='file']",
        "uploader input[type='file']",
        "input[type='file']",
    ],
    new_chat_selectors: &["a[aria-label='New chat' i]", "a[href='/app']"],
    new_chat_confirm_selectors: &["mat-dialog-actions button", "[role='dialog'] button"],
    new_chat_confirm_names: &["New chat"],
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
    hooks: &GeminiHooks,
};
