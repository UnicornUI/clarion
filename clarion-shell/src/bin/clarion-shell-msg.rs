// SPDX-License-Identifier: GPL-3.0-or-later
//! Send one command to the selected Clarion Shell without launching a second shell.
use serde_json::Value;
use std::env;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_REPLY_BYTES: usize = 1 << 20;

const USAGE: &str = "\
usage: clarion-shell-msg [-h] [--json] [command] [arguments ...]

Send one command to the selected Clarion Shell without launching a second shell.

positional arguments:
  command      command name, or a system domain such as
               volume/brightness/media/power/trash/facts (default: spotlight)
  arguments    subcommand and arguments; run 'clarion-shell-msg commands' for
               the catalog

options:
  -h, --help   show this help message and exit
  --json       print the raw JSON reply";

#[derive(Debug, PartialEq)]
struct Cli {
    tokens: Vec<String>,
    json: bool,
}

enum Parsed {
    Run(Cli),
    Help,
}

fn main() {
    let arguments: Vec<String> = env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    std::process::exit(run(arguments));
}

fn parse_arguments(arguments: Vec<String>) -> Result<Parsed, String> {
    let mut json = false;
    let mut positional = Vec::new();
    let mut options_done = false;
    for argument in arguments {
        if !options_done {
            if argument == "--" {
                options_done = true;
                continue;
            }
            if argument == "--json" {
                json = true;
                continue;
            }
            if argument == "-h" || argument == "--help" {
                return Ok(Parsed::Help);
            }
            if argument.starts_with('-') && argument != "-" && !looks_like_negative_number(&argument)
            {
                return Err(format!("unrecognized arguments: {argument}"));
            }
        }
        positional.push(argument);
    }
    let mut tokens: Vec<String> = if positional.is_empty() {
        vec!["spotlight".to_string()]
    } else {
        positional
    };
    for token in &mut tokens {
        let trimmed = token.trim();
        if trimmed.len() == token.len() {
            continue;
        }
        *token = trimmed.to_string();
    }
    tokens.retain(|token| !token.is_empty());
    if tokens.is_empty() {
        return Err("a command is required".to_string());
    }
    Ok(Parsed::Run(Cli { tokens, json }))
}

/// Python's argparse treats negative numbers as values rather than options, so
/// `clarion-shell-msg volume set -1` keeps working in the native client.
fn looks_like_negative_number(argument: &str) -> bool {
    let Some(rest) = argument.strip_prefix('-') else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    if rest.chars().all(|character| character.is_ascii_digit()) {
        return true;
    }
    let mut parts = rest.splitn(2, '.');
    let whole = parts.next().unwrap_or_default();
    let fraction = parts.next().unwrap_or_default();
    whole.chars().all(|character| character.is_ascii_digit())
        && !fraction.is_empty()
        && fraction.chars().all(|character| character.is_ascii_digit())
}

fn select_socket(
    explicit: Option<&str>,
    runtime: Option<&str>,
    canonical_present: bool,
    legacy_present: bool,
) -> Result<PathBuf, String> {
    if let Some(path) = explicit.filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let runtime = runtime.unwrap_or_default();
    if !runtime.starts_with('/') {
        return Err("an absolute XDG_RUNTIME_DIR is required".to_string());
    }
    let runtime = Path::new(runtime);
    let canonical = runtime.join("clarion-shell.sock");
    let legacy = runtime.join("realand-shell.sock");
    if !canonical_present && legacy_present {
        Ok(legacy)
    } else {
        Ok(canonical)
    }
}

fn socket_path() -> Result<PathBuf, String> {
    let explicit = env::var("CLARION_SHELL_SOCKET")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            env::var("REALAND_SHELL_SOCKET")
                .ok()
                .filter(|value| !value.is_empty())
        });
    let runtime = env::var("XDG_RUNTIME_DIR").ok();
    let canonical_present = runtime
        .as_deref()
        .map(|runtime| Path::new(runtime).join("clarion-shell.sock"))
        .is_some_and(|path| std::fs::symlink_metadata(path).is_ok());
    let legacy_present = runtime
        .as_deref()
        .map(|runtime| Path::new(runtime).join("realand-shell.sock"))
        .is_some_and(|path| std::fs::symlink_metadata(path).is_ok());
    select_socket(
        explicit.as_deref(),
        runtime.as_deref(),
        canonical_present,
        legacy_present,
    )
}

fn request(path: &Path, line: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(path).map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| error.to_string())?;
    stream
        .write_all(format!("{line}\n").as_bytes())
        .map_err(|error| error.to_string())?;
    stream
        .shutdown(Shutdown::Write)
        .map_err(|error| error.to_string())?;
    let mut reply = Vec::new();
    let mut buffer = [0u8; 65536];
    while reply.len() < MAX_REPLY_BYTES {
        let read = stream.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        reply.extend_from_slice(&buffer[..read]);
        if buffer[..read].ends_with(b"\n") {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&reply).trim().to_string())
}

/// Build a key-sorted copy so the native client keeps the Python client's
/// stable output even when another workspace dependency enables serde_json's
/// insertion-order map feature.
fn sorted_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = serde_json::Map::new();
            for key in keys {
                sorted.insert(key.clone(), sorted_json(&map[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted_json).collect()),
        other => other.clone(),
    }
}

fn format_json(value: &Value, compact: bool) -> String {
    let sorted = sorted_json(value);
    let formatted = if compact {
        serde_json::to_string(&sorted)
    } else {
        serde_json::to_string_pretty(&sorted)
    };
    formatted.unwrap_or_else(|_| "null".to_string())
}

fn display_value(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::String(text) => text.clone(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => other.to_string(),
    }
}

fn run(arguments: Vec<String>) -> i32 {
    let cli = match parse_arguments(arguments) {
        Ok(Parsed::Help) => {
            println!("{USAGE}");
            return 0;
        }
        Ok(Parsed::Run(cli)) => cli,
        Err(message) => {
            eprintln!("{USAGE}");
            eprintln!("clarion-shell-msg: error: {message}");
            return 2;
        }
    };
    if cli
        .tokens
        .iter()
        .any(|token| token.contains(['\r', '\n', '\0']))
    {
        eprintln!("Clarion Shell IPC: command arguments cannot contain line breaks");
        return 1;
    }
    let line = cli.tokens.join(" ");
    let path = match socket_path() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("Clarion Shell IPC: {error}");
            return 1;
        }
    };
    let text = match request(&path, &line) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("Clarion Shell IPC: {error}");
            return 1;
        }
    };
    if text == "ok" {
        return 0;
    }
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => {
            if text.is_empty() {
                eprintln!("empty reply");
            } else {
                eprintln!("{text}");
            }
            return 1;
        }
    };
    if let Value::Object(map) = &value {
        if matches!(map.get("ok"), Some(Value::Bool(false))) {
            if cli.json {
                println!("{}", format_json(&value, true));
            } else if let Some(Value::Object(error)) = map.get("error") {
                let code = error
                    .get("code")
                    .map(display_value)
                    .unwrap_or_else(|| "error".to_string())
                    .trim()
                    .to_string();
                let message = error
                    .get("message")
                    .map(display_value)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                eprintln!("{}", format!("{code}: {message}").trim_end());
            } else {
                eprintln!("{}", format_json(&value, true));
            }
            return 1;
        }
    }
    println!("{}", format_json(&value, cli.json));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_command_is_spotlight_and_empty_tokens_are_dropped() {
        let Parsed::Run(cli) = parse_arguments(Vec::new()).unwrap() else {
            panic!("expected a command");
        };
        assert_eq!(cli.tokens, vec!["spotlight"]);
        assert!(!cli.json);

        let Parsed::Run(cli) =
            parse_arguments(vec!["  ".into(), " volume ".into(), "".into(), " get ".into()])
                .unwrap()
        else {
            panic!("expected a command");
        };
        assert_eq!(cli.tokens, vec!["volume", "get"]);
    }

    #[test]
    fn json_flag_is_accepted_before_and_after_the_command() {
        for arguments in [
            vec!["--json", "volume", "get"],
            vec!["volume", "--json", "get"],
            vec!["volume", "get", "--json"],
        ] {
            let Parsed::Run(cli) = parse_arguments(
                arguments.into_iter().map(str::to_string).collect(),
            )
            .unwrap() else {
                panic!("expected a command");
            };
            assert!(cli.json);
            assert_eq!(&cli.tokens[..2], &["volume", "get"]);
        }
    }

    #[test]
    fn negative_numbers_are_positional_values() {
        let Parsed::Run(cli) = parse_arguments(
            ["volume", "set", "-12.5"].into_iter().map(str::to_string).collect(),
        )
        .unwrap() else {
            panic!("expected a command");
        };
        assert_eq!(cli.tokens, vec!["volume", "set", "-12.5"]);
        assert!(parse_arguments(vec!["--unknown".into()]).is_err());
        assert!(parse_arguments(vec!["--".into(), "--value".into()]).is_ok());
    }

    #[test]
    fn blank_arguments_are_rejected_before_sending() {
        assert_eq!(
            parse_arguments(vec!["  ".into()]).err().as_deref(),
            Some("a command is required")
        );
    }

    #[test]
    fn socket_selection_matches_the_legacy_fallback_protocol() {
        let canonical = PathBuf::from("/run/user/fixture/clarion-shell.sock");
        let legacy = PathBuf::from("/run/user/fixture/realand-shell.sock");
        assert_eq!(
            select_socket(None, Some("/run/user/fixture"), true, true).unwrap(),
            canonical
        );
        assert_eq!(
            select_socket(None, Some("/run/user/fixture"), false, true).unwrap(),
            legacy
        );
        assert_eq!(
            select_socket(None, Some("/run/user/fixture"), false, false).unwrap(),
            canonical
        );
        assert_eq!(
            select_socket(Some("/new"), Some("/run/user/fixture"), true, true).unwrap(),
            PathBuf::from("/new")
        );
        assert_eq!(
            select_socket(None, Some("relative"), false, false).unwrap_err(),
            "an absolute XDG_RUNTIME_DIR is required"
        );
    }

    #[test]
    fn json_formatting_is_compact_sorted_and_preserves_unicode() {
        let value: Value = serde_json::from_str(
            r#"{"z":1,"a":{"message":"音频服务不可用","ok":false},"b":[1,2]}"#,
        )
        .unwrap();
        let compact = format_json(&value, true);
        assert!(!compact.contains('\n'));
        assert!(compact.contains("音频服务不可用"));
        assert!(compact.starts_with("{\"a\":"));
        let pretty = format_json(&value, false);
        assert!(pretty.contains("\n  "));
        assert_eq!(serde_json::from_str::<Value>(&pretty).unwrap(), value);
    }
}
