//! Headless startup budget for the `--check` path: it reads defaults without
//! scanning or creating XDG directories, prints capability JSON and exits.

use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn check_startup_does_not_scan_or_create_user_directories() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let cache = root.path().join("cache");
    let data = root.path().join("data");
    let started = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_clarion-shell"))
        .args(["--check", "--preview"])
        .env_clear()
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .output()
        .expect("the shell binary starts");
    let elapsed = started.elapsed();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "--check took {elapsed:?}; startup must not do directory scans"
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("capability JSON");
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
