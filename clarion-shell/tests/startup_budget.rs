//! Headless startup budget for the `--check` path: it reads defaults without
//! scanning or creating XDG directories, prints capability JSON and exits.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn check_startup_does_not_scan_or_create_user_directories() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let cache = root.path().join("cache");
    let data = root.path().join("data");
    let started = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_clarion-shell"))
        .args(["--check", "--preview"])
        .env_clear()
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the shell binary starts");
    let pid = child.id() as libc::pid_t;
    let mut status = 0;
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    let waited = unsafe { libc::wait4(pid, &mut status, 0, &mut usage) };
    assert_eq!(waited, pid, "wait4 failed");
    let elapsed = started.elapsed();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_end(&mut stderr)
        .unwrap();
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "stderr: {}",
        String::from_utf8_lossy(&stderr)
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "--check took {elapsed:?}; startup must not do directory scans"
    );
    let max_rss_mib = usage.ru_maxrss as f64 / 1024.;
    assert!(
        max_rss_mib <= 128.,
        "--check startup RSS budget exceeded: {max_rss_mib:.1} MiB"
    );
    let report: serde_json::Value =
        serde_json::from_slice(&stdout).expect("capability JSON");
    assert_eq!(report["toolkit"], "gpui");
    assert_eq!(report["preview"], true);
    assert!(
        !config.exists() && !cache.exists() && !data.exists(),
        "preview --check must not create XDG directories"
    );
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(root.path()).unwrap() {
        entries.push(entry.unwrap().file_name());
    }
    assert!(entries.is_empty(), "--check touched files: {entries:?}");
}
