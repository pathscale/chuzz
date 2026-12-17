# chuzz-agent: driving a web app from the terminal

`chuzz-agent` exists for one workflow: sign in to https://gemini.google.com/ inside Chuzz,
then hand Gemini a task from a terminal and get its reply on stdout. Chuzz is the browser that
does the work. The page is the real Gemini web application running in Chuzz's own engine. There
is no Gemini API call, no Chromium, WebKit or system webview, and no canned answer anywhere in
the path.

Gemini is the first site. Everything site-specific lives in one data table, the site adapter
(`apps/chuzz/src/agent_cli/adapter.rs`): the start URL and the selectors for the prompt editor,
the send control, the latest response, the busy indicator and the sign-in link. Selectors prefer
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
  calls. `logout` stops it.
- The async runtime is nagoya, as in ps-qa. There is no tokio.

## Profile

Default: `<chuzz profile root>/agent/<site>`. Override with `--profile <dir>`. The directory is
created mode 0700 and refused if it is not owner-only. It holds:

| Entry | What |
| --- | --- |
| `cookies/` | The cookie jar. Persistent cookies are written as they change (25 ms debounce), not only at exit, so a signed-in session survives a crash or restart. |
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

3. Close the window, then run `chuzz-agent gemini status`. It reports `signed_in: true` when
   the page shows the prompt editor and no sign-in link.

## Commands

```sh
chuzz-agent gemini login            # start or reattach the host, report sign-in state
chuzz-agent gemini status [--json]  # title, URL, ready state, signed_in, matched selectors
chuzz-agent gemini ask "Explain this code"
chuzz-agent gemini ask --file task.md
cat task.md | chuzz-agent gemini ask
chuzz-agent gemini ask --json "Review this implementation"
chuzz-agent gemini ask --stream "Write a Rust implementation"
chuzz-agent gemini new              # start a new conversation
chuzz-agent gemini logout           # stop the host for this profile
```

Global options: `--profile <dir>`, `--headless-bin <path>` (else `CHUZZ_HEADLESS_BIN`, else
`chuzz-headless` next to `chuzz-agent`), `--timeout-ms <ms>` (default 60000).

The prompt comes from the argument, from `--file`, or from stdin when neither is given. Multiline
text is kept as is. The reply goes to stdout: plain text by default, with code blocks kept
intact, or one JSON object with `--json`. Everything else goes to stderr.

| Exit code | Meaning |
| --- | --- |
| 0 | Success |
| 2 | Usage error |
| 3 | Not signed in (run `login`) |
| 4 | Timed out |
| 5 | Page or runtime error |
| 130 | Interrupted |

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

`login`, `status`, `new` and `logout` work. `ask` stops with a message naming what is
missing, because these are browser capabilities Chuzz does not have yet, not client work:

- Typing into a `contenteditable` element. Gemini's prompt box is one. The control protocol's
  value setting refuses it, and key input has no text-insertion default action.
- The JavaScript the Gemini and Google sign-in pages run: `Date`, labeled statements,
  `super.x`, tagged templates, generators, non-blocking `await`, dynamically inserted scripts,
  ES modules with `import()`, and `XMLHttpRequest`/`fetch` with streamed responses, among others.

Each one is fixed in the engine for all sites. This list shrinks as that work lands. Once a gap
is gone, delete it from here.
