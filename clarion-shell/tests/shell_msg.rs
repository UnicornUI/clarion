//! End-to-end checks for the native `clarion-shell-msg` IPC client.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::process::{Command, Output};
use std::thread;

fn run_cli(arguments: &[&str], reply: &str, socket_name: &str) -> (Output, String) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(socket_name);
    let listener = UnixListener::bind(&path).unwrap();
    let reply = reply.to_string();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        stream.write_all(reply.as_bytes()).unwrap();
        line
    });
    let output = Command::new(env!("CARGO_BIN_EXE_clarion-shell-msg"))
        .args(arguments)
        .env_clear()
        .env("XDG_RUNTIME_DIR", root.path())
        .env("CLARION_SHELL_SOCKET", "")
        .env("REALAND_SHELL_SOCKET", "")
        .output()
        .unwrap();
    let received = server.join().unwrap();
    (output, received)
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn cli_sends_subcommand_arguments_and_formats_json_replies() {
    let reply = r#"{"ok":true,"volume":{"available":true,"percent":42.0,"muted":false}}"#;
    let (output, received) = run_cli(&["volume", "set", "42"], &format!("{reply}\n"), "clarion-shell.sock");
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(received, "volume set 42\n");
    assert_eq!(stderr(&output), "");
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["volume"]["percent"], 42.0);
    assert!(stdout(&output).contains("\n  "));

    let catalogue = r#"{"protocol":1,"commands":[{"name":"volume set"}]}"#;
    let (output, received) = run_cli(
        &["--json", "commands"],
        &format!("{catalogue}\n"),
        "clarion-shell.sock",
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(received, "commands\n");
    assert_eq!(stderr(&output), "");
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["protocol"], 1);
    assert!(!stdout(&output).trim().contains('\n'));
}

#[test]
fn cli_keeps_panel_commands_silent_and_supports_the_legacy_socket() {
    let (output, received) = run_cli(&["close"], "ok\n", "realand-shell.sock");
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert_eq!(stderr(&output), "");
    assert_eq!(received, "close\n");
}

#[test]
fn cli_prints_json_errors_and_rejects_legacy_invalid_replies() {
    let error = r#"{"ok":false,"error":{"code":"unavailable","message":"音频服务不可用"}}"#;
    let (output, received) = run_cli(
        &["volume", "set", "50"],
        &format!("{error}\n"),
        "clarion-shell.sock",
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("unavailable"));
    assert!(stderr(&output).contains("音频服务不可用"));
    assert_eq!(received, "volume set 50\n");

    let (output, _) = run_cli(
        &["--json", "volume", "set", "50"],
        &format!("{error}\n"),
        "clarion-shell.sock",
    );
    assert_eq!(output.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["error"]["code"], "unavailable");

    let (output, received) = run_cli(
        &["unknown"],
        "invalid-command\n",
        "clarion-shell.sock",
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("invalid-command"));
    assert_eq!(received, "unknown\n");
}

#[test]
fn line_breaks_are_rejected_before_connecting() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_clarion-shell-msg"))
        .args(["volume", "set", "1\n2"])
        .env_clear()
        .env("XDG_RUNTIME_DIR", root.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("cannot contain line breaks"));
}

#[test]
fn help_and_missing_commands_exit_without_a_socket() {
    let root = tempfile::tempdir().unwrap();
    let help = Command::new(env!("CARGO_BIN_EXE_clarion-shell-msg"))
        .arg("--help")
        .env_clear()
        .env("XDG_RUNTIME_DIR", root.path())
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(stdout(&help).contains("clarion-shell-msg commands"));

    let missing = Command::new(env!("CARGO_BIN_EXE_clarion-shell-msg"))
        .arg("  ")
        .env_clear()
        .env("XDG_RUNTIME_DIR", root.path())
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(2));
    assert!(stderr(&missing).contains("a command is required"));
}
