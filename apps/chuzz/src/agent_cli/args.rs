use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputMode {
    Text,
    Json,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PromptSource {
    Arg(String),
    File(PathBuf),
    Stdin,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AskCommand {
    pub prompt: PromptSource,
    pub output: OutputMode,
    pub stream: bool,
    /// How long `ask` waits for the reply to finish, from just before sending.
    pub response_timeout: Duration,
    /// A composer mode to switch to before sending (the site plugin's mode names).
    pub mode: Option<String>,
    /// Files to attach through the site's upload input before sending.
    pub attachments: Vec<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command {
    Login { output: OutputMode },
    Status { output: OutputMode },
    Ask(AskCommand),
    New { output: OutputMode },
    Logout { output: OutputMode, keep_data: bool },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CliInvocation {
    pub site: String,
    pub profile_override: Option<PathBuf>,
    pub headless_bin: Option<PathBuf>,
    pub timeout: Duration,
    pub command: Command,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ParseOutcome {
    Help(String),
    Run(CliInvocation),
}

const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_ASK_TIMEOUT_SECS: u64 = 180;

pub fn usage_text() -> String {
    [
        "Usage:",
        "  chuzz-agent [GLOBAL_OPTIONS] <site> <command> [COMMAND_OPTIONS]",
        "",
        "Commands:",
        "  login [--json]",
        "  status [--json]",
        "  ask [--file <PATH>] [--attach <PATH>]... [--json] [--stream] [--timeout-secs <S>] [--mode <NAME>] [PROMPT]",
        "                         --file: read the prompt from a file",
        "                         --attach: upload a file with the prompt (repeatable)",
        "                         --timeout-secs: wait for the reply (default: 180)",
        "                         --mode: switch the composer first (a mode the site has, such as chat)",
        "  new [--json]",
        "  logout [--json] [--keep-data]   (default: stop host, remove cookies and site storage)",
        "",
        "Global options:",
        "  --profile <DIR>        Override profile directory (must remain short enough for Unix socket path)",
        "  --headless-bin <PATH>  Explicit path to chuzz-headless executable",
        "  --timeout-ms <MS>      Control request and startup timeout in milliseconds (default: 60000)",
        "  -h, --help             Print this usage message",
    ]
    .join("\n")
}

pub fn parse_args<I>(args: I) -> Result<ParseOutcome, String>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _program = iter.next();
    let rest: Vec<String> = iter.collect();
    if rest.is_empty() {
        return Err(format!("missing <site> and <command>\n\n{}", usage_text()));
    }

    let mut profile_override: Option<PathBuf> = None;
    let mut headless_bin: Option<PathBuf> = None;
    let mut timeout_ms = DEFAULT_TIMEOUT_MS;
    let mut index = 0usize;
    let mut site: Option<String> = None;

    while index < rest.len() {
        let token = &rest[index];
        match token.as_str() {
            "-h" | "--help" => return Ok(ParseOutcome::Help(usage_text())),
            "--profile" => {
                index += 1;
                let value = rest
                    .get(index)
                    .ok_or_else(|| "--profile requires a directory path".to_owned())?;
                if value.is_empty() {
                    return Err("--profile path cannot be empty".to_owned());
                }
                profile_override = Some(PathBuf::from(value));
                index += 1;
            }
            "--headless-bin" => {
                index += 1;
                let value = rest
                    .get(index)
                    .ok_or_else(|| "--headless-bin requires an executable path".to_owned())?;
                if value.is_empty() {
                    return Err("--headless-bin path cannot be empty".to_owned());
                }
                headless_bin = Some(PathBuf::from(value));
                index += 1;
            }
            "--timeout-ms" => {
                index += 1;
                let value = rest
                    .get(index)
                    .ok_or_else(|| "--timeout-ms requires a positive integer".to_owned())?;
                timeout_ms = parse_timeout_ms(value)?;
                index += 1;
            }
            _ if token.starts_with('-') => {
                return Err(format!("unknown global option: {token}"));
            }
            _ => {
                site = Some(token.clone());
                index += 1;
                break;
            }
        }
    }

    let Some(site) = site else {
        return Err(format!("missing <site> and <command>\n\n{}", usage_text()));
    };

    let Some(subcommand) = rest.get(index) else {
        return Err(format!(
            "missing <command> after site '{site}'\n\n{}",
            usage_text()
        ));
    };
    if subcommand == "-h" || subcommand == "--help" {
        return Ok(ParseOutcome::Help(usage_text()));
    }
    index += 1;

    let tail = &rest[index..];
    let mut tail_output = OutputMode::Text;
    let command = match subcommand.as_str() {
        "login" => {
            if parse_simple_flags(
                tail,
                &mut profile_override,
                &mut headless_bin,
                &mut timeout_ms,
                &mut tail_output,
            )? {
                return Ok(ParseOutcome::Help(usage_text()));
            }
            Command::Login {
                output: tail_output,
            }
        }
        "status" => {
            if parse_simple_flags(
                tail,
                &mut profile_override,
                &mut headless_bin,
                &mut timeout_ms,
                &mut tail_output,
            )? {
                return Ok(ParseOutcome::Help(usage_text()));
            }
            Command::Status {
                output: tail_output,
            }
        }
        "new" => {
            if parse_simple_flags(
                tail,
                &mut profile_override,
                &mut headless_bin,
                &mut timeout_ms,
                &mut tail_output,
            )? {
                return Ok(ParseOutcome::Help(usage_text()));
            }
            Command::New {
                output: tail_output,
            }
        }
        "logout" => {
            // --keep-data is logout-only; strip it before the shared flag parser.
            let keep_data = tail.iter().any(|arg| arg == "--keep-data");
            let shared_tail: Vec<String> = tail
                .iter()
                .filter(|arg| arg.as_str() != "--keep-data")
                .cloned()
                .collect();
            if parse_simple_flags(
                &shared_tail,
                &mut profile_override,
                &mut headless_bin,
                &mut timeout_ms,
                &mut tail_output,
            )? {
                return Ok(ParseOutcome::Help(usage_text()));
            }
            Command::Logout {
                output: tail_output,
                keep_data,
            }
        }
        "ask" => match parse_ask_flags(
            tail,
            &mut profile_override,
            &mut headless_bin,
            &mut timeout_ms,
        )? {
            Some(ask) => Command::Ask(ask),
            None => return Ok(ParseOutcome::Help(usage_text())),
        },
        other => {
            return Err(format!(
                "unknown command '{other}' (expected login, status, ask, new, or logout)"
            ));
        }
    };

    Ok(ParseOutcome::Run(CliInvocation {
        site,
        profile_override,
        headless_bin,
        timeout: Duration::from_millis(timeout_ms),
        command,
    }))
}

fn parse_timeout_ms(raw: &str) -> Result<u64, String> {
    let parsed: u64 = raw
        .parse()
        .map_err(|_| format!("invalid --timeout-ms value '{raw}'"))?;
    if parsed == 0 {
        return Err("--timeout-ms must be greater than zero".to_owned());
    }
    Ok(parsed)
}

fn parse_simple_flags(
    tail: &[String],
    profile_override: &mut Option<PathBuf>,
    headless_bin: &mut Option<PathBuf>,
    timeout_ms: &mut u64,
    output: &mut OutputMode,
) -> Result<bool, String> {
    let mut i = 0usize;
    while i < tail.len() {
        match tail[i].as_str() {
            "-h" | "--help" => return Ok(true),
            "--json" => {
                *output = OutputMode::Json;
                i += 1;
            }
            "--profile" => {
                i += 1;
                let value = tail
                    .get(i)
                    .ok_or_else(|| "--profile requires a directory path".to_owned())?;
                if value.is_empty() {
                    return Err("--profile path cannot be empty".to_owned());
                }
                *profile_override = Some(PathBuf::from(value));
                i += 1;
            }
            "--headless-bin" => {
                i += 1;
                let value = tail
                    .get(i)
                    .ok_or_else(|| "--headless-bin requires an executable path".to_owned())?;
                if value.is_empty() {
                    return Err("--headless-bin path cannot be empty".to_owned());
                }
                *headless_bin = Some(PathBuf::from(value));
                i += 1;
            }
            "--timeout-ms" => {
                i += 1;
                let value = tail
                    .get(i)
                    .ok_or_else(|| "--timeout-ms requires a positive integer".to_owned())?;
                *timeout_ms = parse_timeout_ms(value)?;
                i += 1;
            }
            other => return Err(format!("unexpected argument '{other}'")),
        }
    }
    Ok(false)
}

fn parse_ask_flags(
    tail: &[String],
    profile_override: &mut Option<PathBuf>,
    headless_bin: &mut Option<PathBuf>,
    timeout_ms: &mut u64,
) -> Result<Option<AskCommand>, String> {
    let mut output = OutputMode::Text;
    let mut stream = false;
    let mut response_timeout_secs = DEFAULT_ASK_TIMEOUT_SECS;
    let mut file_path: Option<PathBuf> = None;
    let mut mode: Option<String> = None;
    let mut attachments: Vec<PathBuf> = Vec::new();
    let mut positional_parts: Vec<String> = Vec::new();
    let mut literal_only = false;
    let mut i = 0usize;

    while i < tail.len() {
        let token = &tail[i];
        if literal_only {
            positional_parts.push(token.clone());
            i += 1;
            continue;
        }
        match token.as_str() {
            "--" => {
                literal_only = true;
                i += 1;
            }
            "-h" | "--help" => return Ok(None),
            "--json" => {
                output = OutputMode::Json;
                i += 1;
            }
            "--stream" => {
                stream = true;
                i += 1;
            }
            "--timeout-secs" => {
                i += 1;
                let value = tail
                    .get(i)
                    .ok_or_else(|| "--timeout-secs requires a positive integer".to_owned())?;
                response_timeout_secs = value
                    .parse::<u64>()
                    .ok()
                    .filter(|secs| *secs > 0)
                    .ok_or_else(|| format!("invalid --timeout-secs value '{value}'"))?;
                i += 1;
            }
            "--attach" => {
                i += 1;
                let value = tail
                    .get(i)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "--attach requires a file path".to_owned())?;
                attachments.push(PathBuf::from(value));
                i += 1;
            }
            "--mode" => {
                i += 1;
                let value = tail
                    .get(i)
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| "--mode requires a mode name (e.g. task)".to_owned())?;
                mode = Some(value.trim().to_owned());
                i += 1;
            }
            "--file" => {
                i += 1;
                let value = tail
                    .get(i)
                    .ok_or_else(|| "--file requires a file path".to_owned())?;
                if value.is_empty() {
                    return Err("--file path cannot be empty".to_owned());
                }
                if file_path.is_some() {
                    return Err("--file cannot be specified more than once".to_owned());
                }
                file_path = Some(PathBuf::from(value));
                i += 1;
            }
            "--profile" => {
                i += 1;
                let value = tail
                    .get(i)
                    .ok_or_else(|| "--profile requires a directory path".to_owned())?;
                if value.is_empty() {
                    return Err("--profile path cannot be empty".to_owned());
                }
                *profile_override = Some(PathBuf::from(value));
                i += 1;
            }
            "--headless-bin" => {
                i += 1;
                let value = tail
                    .get(i)
                    .ok_or_else(|| "--headless-bin requires an executable path".to_owned())?;
                if value.is_empty() {
                    return Err("--headless-bin path cannot be empty".to_owned());
                }
                *headless_bin = Some(PathBuf::from(value));
                i += 1;
            }
            "--timeout-ms" => {
                i += 1;
                let value = tail
                    .get(i)
                    .ok_or_else(|| "--timeout-ms requires a positive integer".to_owned())?;
                *timeout_ms = parse_timeout_ms(value)?;
                i += 1;
            }
            _ if token.starts_with('-') => {
                return Err(format!("unknown option for ask: {token}"));
            }
            _ => {
                positional_parts.push(token.clone());
                i += 1;
            }
        }
    }

    if file_path.is_some() && !positional_parts.is_empty() {
        return Err("cannot combine --file with a positional PROMPT argument".to_owned());
    }

    let prompt = if let Some(path) = file_path {
        PromptSource::File(path)
    } else if !positional_parts.is_empty() {
        PromptSource::Arg(positional_parts.join(" "))
    } else {
        PromptSource::Stdin
    };

    Ok(Some(AskCommand {
        prompt,
        output,
        stream,
        response_timeout: Duration::from_secs(response_timeout_secs),
        mode,
        attachments,
    }))
}

pub fn read_prompt(source: &PromptSource) -> Result<String, String> {
    let text = match source {
        PromptSource::Arg(prompt) => prompt.clone(),
        PromptSource::File(path) => std::fs::read_to_string(path)
            .map_err(|error| format!("reading prompt file {}: {error}", path.display()))?,
        PromptSource::Stdin => {
            let mut buffer = String::new();
            std::io::stdin()
                .read_to_string(&mut buffer)
                .map_err(|error| format!("reading prompt from stdin: {error}"))?;
            buffer
        }
    };
    if text.trim().is_empty() {
        return Err("prompt cannot be empty".to_owned());
    }
    Ok(text)
}
