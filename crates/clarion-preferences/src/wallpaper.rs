// SPDX-License-Identifier: GPL-3.0-or-later
//! Wallpaper state shared by the shell and the settings application.

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::{config_directory, read_object, Environment};

pub const WALLPAPER_FILE: &str = "wallpaper.json";
pub const HISTORY_LIMIT: usize = 8;
const MAX_BYTES: u64 = 65_536;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WallpaperState {
    pub current: Option<PathBuf>,
    pub history: Vec<PathBuf>,
}

impl WallpaperState {
    /// Strict read: a missing file is `None`, a malformed or unsupported file
    /// is an error. Callers that only render a preview use [`Self::existing`].
    pub fn read(environment: &Environment) -> Result<Option<Self>> {
        let file = config_directory(environment)?.join(WALLPAPER_FILE);
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        anyhow::ensure!(bytes.len() as u64 <= MAX_BYTES, "壁纸配置过大");
        let json: Value = serde_json::from_slice(&bytes)?;
        anyhow::ensure!(json["version"] == 1, "壁纸配置版本无效");
        let current = json["path"].as_str().context("壁纸配置缺少路径")?;
        let history = json
            .get("history")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(Value::as_str)
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        Ok(Some(Self {
            current: Some(PathBuf::from(current)),
            history,
        }))
    }

    /// The current wallpaper and up to `limit` existing history entries. A
    /// missing or malformed file degrades to an empty state for previews.
    pub fn existing(environment: &Environment, limit: usize) -> Self {
        let state = Self::read(environment).ok().flatten().unwrap_or_default();
        let mut history = Vec::new();
        let current = state.current.filter(|path| path.is_file());
        if let Some(current) = &current {
            history.push(current.clone());
        }
        for path in state.history {
            if history.len() >= limit {
                break;
            }
            if path.is_file() && !history.contains(&path) {
                history.push(path);
            }
        }
        Self {
            current: current.or_else(|| history.first().cloned()),
            history,
        }
    }
}

pub fn read(environment: &Environment) -> Result<Option<WallpaperState>> {
    WallpaperState::read(environment)
}

pub fn existing(environment: &Environment, limit: usize) -> WallpaperState {
    WallpaperState::existing(environment, limit)
}

/// Save `path` as the current wallpaper while preserving unknown keys. The
/// caller is responsible for validating that the image is readable.
pub fn save(environment: &Environment, path: &Path) -> Result<()> {
    let directory = config_directory(environment)?;
    let file = directory.join(WALLPAPER_FILE);
    let mut object = read_object(&file)?;
    let path_text = path.to_string_lossy().to_string();
    let mut history = object
        .get("history")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    history.retain(|entry| entry != &path_text);
    history.insert(0, path_text.clone());
    history.truncate(HISTORY_LIMIT);
    object.insert("version".into(), 1.into());
    object.insert("path".into(), path_text.into());
    object.insert("mode".into(), "fill".into());
    object.insert(
        "history".into(),
        Value::Array(history.into_iter().map(Value::String).collect()),
    );
    fs::create_dir_all(&directory)?;
    let mut temp = tempfile::NamedTempFile::new_in(&directory)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    serde_json::to_writer(&mut temp, &object)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    temp.persist(&file).context("Save wallpaper atomically")?;
    File::open(&directory)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(root: &Path) -> Environment {
        [
            ("HOME".to_owned(), root.to_string_lossy().into_owned()),
            (
                "XDG_CONFIG_HOME".to_owned(),
                root.to_string_lossy().into_owned(),
            ),
        ]
        .into()
    }

    #[test]
    fn save_round_trips_and_preserves_unknown_fields() {
        let root = tempfile::tempdir().unwrap();
        let env = environment(root.path());
        let directory = config_directory(&env).unwrap();
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join(WALLPAPER_FILE),
            r#"{"version":1,"path":"/old.png","mode":"stretch","custom":42}"#,
        )
        .unwrap();

        let first = root.path().join("first.png");
        let second = root.path().join("second.png");
        fs::write(&first, b"a").unwrap();
        fs::write(&second, b"b").unwrap();
        save(&env, &first).unwrap();
        save(&env, &second).unwrap();

        let state = WallpaperState::read(&env).unwrap().unwrap();
        assert_eq!(state.current.as_deref(), Some(second.as_path()));
        assert_eq!(
            state.history,
            vec![second.clone(), first.clone()]
        );
        let text = fs::read_to_string(directory.join(WALLPAPER_FILE)).unwrap();
        let json: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["custom"], 42);
        assert_eq!(json["mode"], "fill");
    }

    #[test]
    fn existing_filters_missing_paths_and_deduplicates() {
        let root = tempfile::tempdir().unwrap();
        let env = environment(root.path());
        let directory = config_directory(&env).unwrap();
        fs::create_dir_all(&directory).unwrap();
        let present = root.path().join("present.png");
        fs::write(&present, b"x").unwrap();
        fs::write(
            directory.join(WALLPAPER_FILE),
            format!(
                r#"{{"version":1,"path":"{}","history":["{}","{}","{}"]}}"#,
                present.display(),
                present.display(),
                present.display(),
                root.path().join("missing.png").display()
            ),
        )
        .unwrap();
        let state = WallpaperState::existing(&env, 6);
        assert_eq!(state.current.as_deref(), Some(present.as_path()));
        assert_eq!(state.history, vec![present]);
    }

    #[test]
    fn malformed_and_missing_files_are_distinguished() {
        let root = tempfile::tempdir().unwrap();
        let env = environment(root.path());
        assert_eq!(WallpaperState::read(&env).unwrap(), None);
        let directory = config_directory(&env).unwrap();
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(WALLPAPER_FILE), b"{").unwrap();
        assert!(WallpaperState::read(&env).is_err());
        assert_eq!(WallpaperState::existing(&env, 6), WallpaperState::default());
    }
}
