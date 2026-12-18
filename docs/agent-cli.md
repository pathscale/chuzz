# chuzz-agent: driving a web app from the terminal

`chuzz-agent` exists for one workflow: sign in to https://gemini.google.com/ inside Chuzz,
then hand Gemini a task from a terminal and get its reply on stdout. Chuzz is the browser that
does the work. The page is the real Gemini web application running in Chuzz's own engine. There
is no Gemini API call, no Chromium, WebKit or system webview, and no canned answer anywhere in
the path.

Gemini is the first site. Everything site-specific lives in one data table, the site adapter
(`apps/chuzz/src/agent_cli/adapter.rs`): the start URL and the selectors for the prompt editor,
the send control, the latest response, the busy indicator, the sign-in link and the signed-in account controls. Selectors prefer
ARIA roles and labels over class names. The engine carries no Gemini knowledge. When Gemini does
not work, the fix is a missing browser capability in Chuzz or ps-blitz, made for every site.

## How it fits together

```
chuzz-agent  --(local MCP control socket)-->  chuzz-headless  -->  gemini.google.com
     |                                             |
     +--------- one profile directory -------------+
                (cookies, descriptor, session record)
```

- `chuzz-agent` speaks the existing control protocol (`blitz.agent.control`,
  `blitz.diagnostics`, `evaluate`, `waitForIdle`), the same one `ps-qa` uses. See
  [inspection.md](inspection.md).
- It starts one `chuzz-headless` per profile in QA mode with `CHUZZ_PROFILE_DIR` and
  `CHUZZ_CACHE_DIR` set to the profile, and keeps it alive between commands. Later commands
  reattach to it (pid and descriptor are checked), so a conversation stays open across `ask`
  calls. `logout` stops it (and, unless `--keep-data` is given, signs the profile out; see
  [Logout](#logout)).
- The async runtime is nagoya, as in ps-qa. There is no tokio.

## Profile

Default: `<chuzz profile root>/agent/<site>`. Override with `--profile <dir>`.

Permissions are validated before anything else, and an existing directory is never changed:

- A directory that does not exist is created by the client with mode 0700 (missing parent
  directories too).
- An existing directory is used as is only if it is a real directory (not a symlink), owned by
  the current user, with no group or other permission bits (0700 or narrower). A symlink or a
  directory owned by someone else is refused.
- An existing directory with a wider mode is refused, and the error prints the exact command to
  run yourself, for example `chmod 700 '<profile>'`. The client does not chmod it for you.

The same check applies to the `tmp/` directory inside the profile. The profile holds:

| Entry | What |
| --- | --- |
| `cookies/` | The cookie jar. Persistent cookies are written as they change (25 ms debounce), not only at exit, so a signed-in session survives a crash or restart. |
| `local-storage.json` | Persisted site (local) storage. |
| `control/` | The control socket and descriptor of the running host, owner-only. |
| `agent-session.json` | pid and descriptor of the running host, for reattachment. |
| `headless.stderr.log` | The host's stderr. |

Unix socket paths are short (about 104 bytes on macOS), so a deep `--profile` path is refused
with an error rather than failing later.

The profile holds a live Google session. Never copy it, commit it or attach it to a report.
Diagnostics print page titles, URLs, ready state and which selector matched. They never print
cookies, tokens or page content beyond what a command was asked to return.

## Signing in

Google sign-in is interactive and stays that way: the account owner types the password and
completes any second factor or challenge. Nothing here automates or bypasses that.

1. `chuzz-agent gemini login` starts the host on the profile and reports whether it is signed in.
2. If not, open the windowed browser on the same profile and sign in by hand:

   ```sh
   CHUZZ_PROFILE_DIR=<profile> CHUZZ_CACHE_DIR=<profile> chuzz-gui https://gemini.google.com/
   ```

3. Close the window, then run `chuzz-agent gemini status`.

### How sign-in state is decided

The prompt editor proves nothing: Gemini shows it to signed-out users too. `status` and `login`
decide from positive evidence and print `auth` (`signed_in`, `signed_out` or `unknown`) with an
`auth_reason`. The JSON output has the same `authState` and `authReason`, plus `signedIn`, which
is true only for `signed_in`.

| `auth` | When |
| --- | --- |
| `signed_in` | The page is on `gemini.google.com`, shows account evidence, and no sign-in control is visible. Account evidence is a visible link to `accounts.google.com/SignOutOptions`, or a visible element whose `aria-label` is `Google Account` followed by `:`, `(` or `-` and a name or email. |
| `signed_out` | The page is on `accounts.google.com`, or a visible Sign in link or button is present on `gemini.google.com` (`aria-label` containing `Sign in`, or a link to `accounts.google.com/ServiceLogin`). |
| `unknown` | Anything else: a different host, or no sign-in control and no account evidence. |

`unknown` is never treated as signed in. `status`, `login` and `ask` exit 3 for both
`signed_out` and `unknown`. The reason names selectors and hosts only. It never includes the
account name or email.

## Commands

```sh
chuzz-agent gemini login            # start or reattach the host, report sign-in state
chuzz-agent gemini status [--json]  # title, URL, ready state, auth + reason, matched selectors
chuzz-agent gemini ask "Explain this code"
chuzz-agent gemini ask --file task.md
cat task.md | chuzz-agent gemini ask
chuzz-agent gemini ask --json "Review this implementation"
chuzz-agent gemini ask --stream "Write a Rust implementation"
chuzz-agent gemini ask --timeout-secs 600 --file long-task.md
chuzz-agent gemini new              # start a new conversation
chuzz-agent gemini logout           # stop the host, remove cookies and site storage
chuzz-agent gemini logout --keep-data  # only stop the host
```

Global options: `--profile <dir>`, `--headless-bin <path>` (else `CHUZZ_HEADLESS_BIN`, else
`chuzz-headless` next to `chuzz-agent`), `--timeout-ms <ms>` (default 60000, per control
request). `ask --timeout-secs <s>` bounds the wait for the whole reply (default 180).

The prompt comes from the argument, from `--file`, or from stdin when neither is given. Multiline
text is kept as is; outer whitespace is trimmed. The reply goes to stdout and nothing else does:
the trimmed `innerText` of the newest model reply plus a newline, or one JSON object
(`site`, `response`, `href`, `elapsedMs`) with `--json`. Progress and diagnostics go to stderr.

`ask` continues the conversation the host has open. `new` loads https://gemini.google.com/app,
which is a fresh chat; the next `ask` starts there.

With `--stream`, text is printed as the reply grows, appended only. If the page rewrites text
already printed, streaming pauses; at completion the rest is printed when the final reply still
starts with what was printed, otherwise the final reply follows in full after a newline (stderr
says so). With `--json --stream`, each new piece is a `{"delta": "..."}` line before the final
object.

| Exit code | Meaning |
| --- | --- |
| 0 | Success |
| 2 | Usage error |
| 3 | Not signed in, or sign-in state unknown (run `login`) |
| 4 | Timed out (control request, or no complete reply within `--timeout-secs`) |
| 5 | Page or runtime error (no editor, prompt did not land, send had no effect) |
| 6 | Reply finished but no text could be extracted |
| 130 | Interrupted |

## How `ask` drives the page

All selectors are in the adapter table (`apps/chuzz/src/agent_cli/adapter.rs`); the steps are
in `apps/chuzz/src/agent_cli/ask.rs`. Every step uses the existing control requests: `evaluate`,
`waitForIdle`, `inspect`, and `act` (focus, click, key input).

1. Preconditions. Reattach or start the host. If the page is not on gemini.google.com (and not
   on the Google sign-in host) load the adapter URL. The sign-in check is the same probe and
   classifier `status` uses (see [How sign-in state is decided](#how-sign-in-state-is-decided)).
   `ask` goes on only when `auth` is `signed_in`. For `signed_out` and `unknown` it exits 3 and
   stderr names the state and the reason, never the account.
2. Baseline. Wait while an earlier reply is still generating, then count the elements matching
   each response selector.
3. Prompt. A page script finds the editor, tags it `data-chuzz-agent="editor"`, focuses it and
   empties any leftover draft with DOM node calls. The tagged node is looked up in the semantic
   tree and given engine focus. Prompts up to 256 characters are typed with engine key input
   (Shift+Enter for line breaks) if the first key shows up in the editor. Otherwise the text is
   inserted at the end of the editor in 4 KiB chunks by a page script: `execCommand('insertText')`
   when the page supports it, else DOM text nodes in `<p>` blocks plus an `input` event, which
   the editor's mutation observer picks up. Never `innerHTML`. The editor text is then compared
   with the prompt, whitespace ignored.
4. Send. The first enabled send button is tagged and clicked through the semantic tree; with no
   enabled button, Enter is pressed in the editor. The send counts as taken when a new reply
   appears, something goes busy, or the editor empties within 15 s; otherwise Enter is tried once.
5. Completion. Every 500 ms: the newest element of the first response selector whose count
   grew is the reply. It is done when no busy selector matches and its text is non-empty and the
   same as on the previous poll. Polls sleep between `evaluate` calls and stop at the deadline.
6. Extraction. The reply text is the `innerText` (else `textContent`) of the first
   response-text match inside the reply, else of the reply element, trimmed.

| Adapter field | Gemini value | Used for |
| --- | --- | --- |
| `editor_selectors` | `div[role='textbox'][aria-label*='prompt' i]`, ..., `div.ql-editor[contenteditable='true']` | Prompt box |
| `send_selectors` | `button[aria-label*='Send message' i]`, `button[aria-label='Send']`, `button[aria-label*='Submit' i]`, `button.send-button` | Send button (first enabled) |
| `send_names` | `Send message`, `Send`, `Submit` | Semantic fallback for the send button |
| `response_selectors` | `model-response`, `[data-message-author-role='model']`, `.model-response-text` | One element per reply |
| `response_text_selectors` | `message-content`, `.markdown`, `.model-response-text` | Reply body inside a reply |
| `busy_selectors` | `button[aria-label*='Stop response' i]`, `button[aria-label*='Stop generating' i]` | Generating, anywhere |
| `response_busy_selectors` | `[aria-busy='true']` | Generating, inside the newest reply |

When Gemini changes its markup, update the table; `status --json` shows which editor, send,
busy and sign-in selectors matched.

### Manual check

On a signed-in profile:

1. `chuzz-agent gemini new`, then `chuzz-agent gemini ask "Reply with the single word PONG"`.
   Expect `PONG` on stdout, exit 0, and stderr naming the insertion path used.
2. `chuzz-agent gemini ask "What word did you just reply with?"` continues the chat (mentions
   PONG).
3. `printf 'line one\nline two\n' | chuzz-agent gemini ask --stream` prints text as it grows and
   ends with a newline. Add `--json` to see delta lines and the final object.
4. `chuzz-agent gemini ask --timeout-secs 1 "Write a long essay"` exits 4.
5. `chuzz-agent --profile <empty dir> gemini ask hi` exits 3, prints the auth state and reason,
   and says to run `login`.

## Logout

`logout` is destructive on purpose: it must leave the profile signed out. It does this, in order:

1. Stops the running host for the profile (SIGTERM) and removes its descriptor, socket and
   `agent-session.json`.
2. Waits up to 5 seconds for the host to exit. If it does not, `logout` fails and removes no
   data, because a live host rewrites cookies as they change.
3. Removes `cookies/` (the whole cookie jar) and `local-storage.json` (persisted site storage)
   from the profile directory. A symlink in either place is refused, not followed.
4. Prints what it removed: each path and how many files it held, never any contents. JSON output
   has `stoppedPreviousHost`, `keptData` and `removed` (a list of `path` and `files`).

Nothing else in the profile is touched. `logout --keep-data` only does step 1: the host stops and
the cookies and site storage stay, so the next command starts a host that is still signed in.

## Building

```sh
cargo build -p chuzz --bin chuzz-agent --bin chuzz-headless \
  --no-default-features --features capture,javascript,legacy-bullshit
```

Google serves RSA certificate chains, which the default ChaCha20 + ECC policy refuses. Today
the only feature that accepts them is `legacy-bullshit`, which also offers an AES suite.
ps-blitz master has a narrower `blitz-net` feature, `rsa-verify`: RSA certificate verification
only, with ChaCha20-Poly1305 the only cipher offered. Once a ps-blitz-net release carries it,
chuzz gets a matching `rsa-verify` feature and this command switches to it.

## What the engine still has to provide

`login`, `status`, `new`, `logout` and `ask` are implemented. These browser capabilities are
still missing, and are fixed in the engine, not the client:

- Typing into a `contenteditable` element. Gemini's prompt box is one. The control protocol's
  value setting refuses it, and key input has no text-insertion default action. Until it does,
  `ask` falls back to page text insertion (step 3 above); once key input types into
  `contenteditable`, short prompts take the key path with no client change.
- The JavaScript the Gemini and Google sign-in pages run: `Date`, labeled statements,
  `super.x`, tagged templates, generators, non-blocking `await`, dynamically inserted scripts,
  ES modules with `import()`, and `XMLHttpRequest`/`fetch` with streamed responses, among others.

Each one is fixed in the engine for all sites. This list shrinks as that work lands. Once a gap
is gone, delete it from here.
