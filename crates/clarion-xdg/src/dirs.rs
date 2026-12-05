// SPDX-License-Identifier: GPL-3.0-or-later
//! XDG directory conventions shared by Clarion's desktop binaries.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::files::read_text_bounded;
use crate::Environment;

/// The XDG base directories, resolved from an explicit environment snapshot.
#[derive(Clone, Debug, Default)]
pub struct PlatformDirs {
    home: Option<PathBuf>,
    data_home: Option<PathBuf>,
    data_dirs: Vec<PathBuf>,
    config_home: Option<PathBuf>,
    config_dirs: Vec<PathBuf>,
    cache_home: Option<PathBuf>,
    state_home: Option<PathBuf>,
}

impl PlatformDirs {
    pub fn from_env(environment: &Environment) -> Self {
        let home = absolute_env(environment, "HOME");
        let data_home = absolute_env(environment, "XDG_DATA_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".local/share")));
        let data_dirs = split_dirs(
            environment.get("XDG_DATA_DIRS").map(String::as_str),
            &["/usr/local/share", "/usr/share"],
        );
        let config_home = absolute_env(environment, "XDG_CONFIG_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".config")));
        let config_dirs = split_dirs(
            environment.get("XDG_CONFIG_DIRS").map(String::as_str),
            &["/etc/xdg"],
        );
        let cache_home = absolute_env(environment, "XDG_CACHE_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".cache")));
        let state_home = absolute_env(environment, "XDG_STATE_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".local/state")));
        Self {
            home,
            data_home,
            data_dirs,
            config_home,
            config_dirs,
            cache_home,
            state_home,
        }
    }

    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    pub fn data_home(&self) -> Option<&Path> {
        self.data_home.as_deref()
    }

    pub fn data_dirs(&self) -> &[PathBuf] {
        &self.data_dirs
    }

    /// Data roots with `leaf` appended, in search order and deduplicated.
    pub fn data_roots(&self, leaf: &str) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(home) = &self.data_home {
            roots.push(under(home, leaf));
        }
        roots.extend(self.data_dirs.iter().map(|root| under(root, leaf)));
        dedupe(roots)
    }

    pub fn config_home(&self) -> Option<&Path> {
        self.config_home.as_deref()
    }

    pub fn config_dirs(&self) -> &[PathBuf] {
        &self.config_dirs
    }

    pub fn config_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(home) = &self.config_home {
            roots.push(home.clone());
        }
        roots.extend(self.config_dirs.iter().cloned());
        dedupe(roots)
    }

    pub fn cache_home(&self) -> Option<&Path> {
        self.cache_home.as_deref()
    }

    pub fn state_home(&self) -> Option<&Path> {
        self.state_home.as_deref()
    }
}

/// Clarion's private configuration namespace, with the legacy Realand name as
/// a fallback only when the canonical directory does not exist at all.
pub fn clarion_config_dir(environment: &Environment) -> Result<PathBuf> {
    let dirs = PlatformDirs::from_env(environment);
    let root = dirs
        .config_home()
        .context("An absolute HOME directory is required for user files")?;
    Ok(namespace(root, "clarion-shell", "realand-shell"))
}

/// Clarion's private state namespace (`$XDG_STATE_HOME/clarion-shell`).
pub fn clarion_state_dir(environment: &Environment) -> Result<PathBuf> {
    let dirs = PlatformDirs::from_env(environment);
    let root = dirs
        .state_home()
        .context("An absolute HOME directory is required for user state")?;
    Ok(namespace(root, "clarion-shell", "realand-shell"))
}

/// Clarion's cache namespace (`$XDG_CACHE_HOME/clarion`). Cache is disposable
/// and deliberately has no legacy alias.
pub fn clarion_cache_dir(environment: &Environment) -> Result<PathBuf> {
    let dirs = PlatformDirs::from_env(environment);
    Ok(dirs
        .cache_home()
        .context("An absolute HOME directory is required for user cache")?
        .join("clarion"))
}

/// `$XDG_*_DIR` values from `user-dirs.dirs`, with spec defaults for missing
/// keys. Values are data, never shell code: command substitution, backticks,
/// newlines and NUL are rejected, and the result must be absolute.
#[derive(Clone, Debug, Default)]
pub struct UserDirs {
    home: PathBuf,
    entries: BTreeMap<String, PathBuf>,
}

impl UserDirs {
    pub fn load(environment: &Environment) -> Option<Self> {
        let dirs = PlatformDirs::from_env(environment);
        let home = dirs.home()?.to_path_buf();
        let config = dirs.config_home()?;
        let text = read_text_bounded(&config.join("user-dirs.dirs"), 1024 * 1024).ok();
        Some(match text {
            Some(text) => Self::parse(&text, &home),
            None => Self::parse("", &home),
        })
    }

    pub fn parse(text: &str, home: &Path) -> Self {
        let mut entries = BTreeMap::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .unwrap_or(value);
            if value.chars().any(|ch| matches!(ch, '`' | '\r' | '\0')) || value.contains("$(") {
                continue;
            }
            let expanded = value
                .replace("${HOME}", &home.to_string_lossy())
                .replace("$HOME", &home.to_string_lossy());
            let path = PathBuf::from(expanded);
            if path.is_absolute() {
                entries.insert(key.to_owned(), path);
            }
        }
        Self {
            home: home.to_path_buf(),
            entries,
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn get(&self, key: &str) -> Option<&Path> {
        self.entries.get(key).map(PathBuf::as_path)
    }

    /// The configured directory, or the spec default below `$HOME`.
    pub fn path(&self, key: &str, default: &str) -> PathBuf {
        self.entries
            .get(key)
            .cloned()
            .unwrap_or_else(|| self.home.join(default))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.entries
            .iter()
            .map(|(key, path)| (key.as_str(), path.as_path()))
    }
}

fn under(root: &Path, leaf: &str) -> PathBuf {
    if leaf.is_empty() {
        root.to_path_buf()
    } else {
        root.join(leaf)
    }
}

fn absolute_env(environment: &Environment, key: &str) -> Option<PathBuf> {
    environment
        .get(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn split_dirs(value: Option<&str>, defaults: &[&str]) -> Vec<PathBuf> {
    let Some(value) = value else {
        return defaults.iter().map(PathBuf::from).collect();
    };
    let mut dirs: Vec<PathBuf> = value
        .split(':')
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .collect();
    if dirs.is_empty() {
        dirs.extend(defaults.iter().map(PathBuf::from));
    }
    dedupe(dirs)
}

fn dedupe(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    paths
}

fn namespace(root: &Path, canonical: &str, legacy: &str) -> PathBuf {
    let canonical = root.join(canonical);
    let legacy = root.join(legacy);
    if fs::symlink_metadata(&canonical)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        && fs::symlink_metadata(&legacy).is_ok()
    {
        return legacy;
    }
    canonical
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(pairs: &[(&str, &str)]) -> Environment {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn data_roots_prefer_the_user_home_and_keep_system_defaults() {
        let dirs = PlatformDirs::from_env(&environment(&[("HOME", "/home/me")]));
        assert_eq!(dirs.data_home(), Some(Path::new("/home/me/.local/share")));
        assert_eq!(
            dirs.data_roots("applications"),
            vec![
                PathBuf::from("/home/me/.local/share/applications"),
                PathBuf::from("/usr/local/share/applications"),
                PathBuf::from("/usr/share/applications"),
            ]
        );
    }

    #[test]
    fn relative_xdg_values_fall_back_to_absolute_home() {
        let dirs = PlatformDirs::from_env(&environment(&[
            ("HOME", "/home/me"),
            ("XDG_DATA_HOME", "relative"),
            ("XDG_DATA_DIRS", "relative:also-relative"),
        ]));
        assert_eq!(dirs.data_home(), Some(Path::new("/home/me/.local/share")));
        assert_eq!(
            dirs.data_dirs(),
            [Path::new("/usr/local/share"), Path::new("/usr/share")]
        );
    }

    #[test]
    fn canonical_namespace_is_authoritative_even_for_a_dangling_symlink() {
        let root = tempfile::tempdir().unwrap();
        let mut env = environment(&[("HOME", root.path().to_str().unwrap())]);
        env.insert(
            "XDG_CONFIG_HOME".into(),
            root.path().to_string_lossy().into_owned(),
        );
        let legacy = root.path().join("realand-shell");
        fs::create_dir(&legacy).unwrap();
        assert_eq!(clarion_config_dir(&env).unwrap(), legacy);
        let canonical = root.path().join("clarion-shell");
        std::os::unix::fs::symlink(root.path().join("missing"), &canonical).unwrap();
        assert_eq!(clarion_config_dir(&env).unwrap(), canonical);
    }

    #[test]
    fn relative_config_falls_back_only_to_explicit_absolute_home() {
        assert!(clarion_config_dir(&environment(&[])).is_err());
        let env = environment(&[
            ("HOME", "/tmp/fixture-home"),
            ("XDG_CONFIG_HOME", "relative"),
        ]);
        assert_eq!(
            clarion_config_dir(&env).unwrap(),
            PathBuf::from("/tmp/fixture-home/.config/clarion-shell")
        );
    }

    #[test]
    fn user_dirs_expand_home_and_reject_shell_substitution() {
        let text = "# written by xdg-user-dirs-update\n\
                    XDG_DESKTOP_DIR=\"$HOME/桌面\"\n\
                    XDG_PICTURES_DIR=\"${HOME}/Pictures\"\n\
                    XDG_DOWNLOAD_DIR=\"$(touch /tmp/not-run)\"\n\
                    XDG_DOCUMENTS_DIR=\"relative\"\n";
        let dirs = UserDirs::parse(text, Path::new("/home/me"));
        assert_eq!(
            dirs.path("XDG_DESKTOP_DIR", "Desktop"),
            PathBuf::from("/home/me/桌面")
        );
        assert_eq!(
            dirs.path("XDG_PICTURES_DIR", "Pictures"),
            PathBuf::from("/home/me/Pictures")
        );
        assert_eq!(
            dirs.path("XDG_DOWNLOAD_DIR", "Downloads"),
            PathBuf::from("/home/me/Downloads")
        );
        assert_eq!(
            dirs.path("XDG_DOCUMENTS_DIR", "Documents"),
            PathBuf::from("/home/me/Documents")
        );
    }

    #[test]
    fn user_dirs_load_from_the_config_home() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("user-dirs.dirs"),
            "XDG_DESKTOP_DIR=\"$HOME/Desktop\"\n",
        )
        .unwrap();
        let env = environment(&[
            ("HOME", root.path().to_str().unwrap()),
            ("XDG_CONFIG_HOME", config.to_str().unwrap()),
        ]);
        let dirs = UserDirs::load(&env).unwrap();
        assert_eq!(
            dirs.path("XDG_DESKTOP_DIR", "Desktop"),
            root.path().join("Desktop")
        );
    }
}
