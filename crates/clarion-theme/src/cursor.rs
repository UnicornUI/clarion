// SPDX-License-Identifier: GPL-3.0-or-later
//! Xcursor theme search order and inheritance.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use clarion_xdg::{read_text_bounded, Environment};

const MAX_THEME_BYTES: u64 = 1024 * 1024;
const MAX_INHERITED_THEMES: usize = 128;

#[derive(Debug)]
pub struct CursorTheme {
    pub name: String,
    paths: Vec<PathBuf>,
}

impl CursorTheme {
    pub fn new(name: &str) -> Self {
        Self::from_env(&std::env::vars().collect(), name)
    }

    pub fn from_env(environment: &Environment, name: &str) -> Self {
        let variable = |key: &str| {
            environment
                .get(key)
                .filter(|value| !value.is_empty())
                .cloned()
        };
        let home = variable("HOME").map(PathBuf::from);
        let expand = |path: PathBuf| {
            if let Ok(tail) = path.strip_prefix("~") {
                home.as_ref().map(|home| home.join(tail))
            } else {
                Some(path)
            }
        };
        let mut paths = Vec::new();
        if let Some(search) = variable("XCURSOR_PATH") {
            paths.extend(
                search
                    .split(':')
                    .filter(|path| !path.is_empty())
                    .filter_map(|path| expand(PathBuf::from(path))),
            );
        } else {
            if let Some(data) = variable("XDG_DATA_HOME") {
                paths.extend(expand(PathBuf::from(data)));
            } else if let Some(home) = &home {
                paths.push(home.join(".local/share/icons"));
            }
            if let Some(home) = &home {
                paths.push(home.join(".icons"));
            }
            if let Some(data) = variable("XDG_DATA_DIRS") {
                paths.extend(
                    data.split(':')
                        .filter(|path| !path.is_empty())
                        .filter_map(|path| expand(PathBuf::from(path)))
                        .map(|path| path.join("icons")),
                );
            } else {
                paths.extend([
                    PathBuf::from("/usr/local/share/icons"),
                    PathBuf::from("/usr/share/icons"),
                ]);
            }
            paths.push(PathBuf::from("/usr/share/pixmaps"));
            if let Some(home) = &home {
                paths.push(home.join(".cursors"));
            }
            paths.push(PathBuf::from("/usr/share/cursors/xorg-x11"));
        }
        Self {
            name: name.to_owned(),
            paths,
        }
    }

    pub fn resolve(&self, icon: &str) -> Option<PathBuf> {
        self.find(&self.name, icon, &mut HashSet::new())
    }

    fn find(&self, name: &str, icon: &str, visited: &mut HashSet<String>) -> Option<PathBuf> {
        if visited.len() >= MAX_INHERITED_THEMES || !visited.insert(name.to_owned()) {
            return None;
        }
        let directories: Vec<_> = self
            .paths
            .iter()
            .map(|path| path.join(name))
            .filter(|path| path.is_dir())
            .collect();
        for directory in &directories {
            let path = directory.join("cursors").join(icon);
            if path.is_file() {
                return Some(path);
            }
        }
        for directory in directories {
            let inherited = inherits(&directory.join("index.theme"))
                .or_else(|| (name != "default").then(|| "default".to_owned()));
            if let Some(inherited) = inherited {
                if let Some(path) = self.find(&inherited, icon, visited) {
                    return Some(path);
                }
            }
        }
        None
    }
}

fn inherits(path: &Path) -> Option<String> {
    let content = read_text_bounded(path, MAX_THEME_BYTES).ok()?;
    for line in content.lines() {
        let Some(rest) = line.strip_prefix("Inherits") else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let token = rest
            .trim_start_matches(|ch: char| ch.is_whitespace() || ch == ';' || ch == ',')
            .split(|ch: char| ch.is_whitespace() || ch == ';' || ch == ',')
            .next()?;
        if !token.is_empty() {
            return Some(token.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn follows_cursor_theme_inheritance_and_default() {
        let root = tempfile::tempdir().unwrap();
        let env: Environment = [("HOME".into(), root.path().to_string_lossy().into_owned())].into();
        let theme = root.path().join(".icons/Test");
        fs::create_dir_all(theme.join("cursors")).unwrap();
        fs::write(theme.join("index.theme"), "Inherits=Parent\n").unwrap();
        let inherited = root.path().join(".icons/Parent/cursors/pointer");
        fs::create_dir_all(inherited.parent().unwrap()).unwrap();
        fs::write(&inherited, b"cursor").unwrap();
        let theme = CursorTheme::from_env(&env, "Test");
        assert_eq!(theme.resolve("pointer"), Some(inherited));
        assert_eq!(theme.resolve("missing"), None);
    }

    #[test]
    fn xcursor_path_takes_precedence() {
        let root = tempfile::tempdir().unwrap();
        let env: Environment = [
            ("HOME".into(), root.path().to_string_lossy().into_owned()),
            (
                "XCURSOR_PATH".into(),
                root.path().join("custom").to_string_lossy().into_owned(),
            ),
        ]
        .into();
        let cursor = root.path().join("custom/Test/cursors/pointer");
        fs::create_dir_all(cursor.parent().unwrap()).unwrap();
        fs::write(&cursor, b"cursor").unwrap();
        let theme = CursorTheme::from_env(&env, "Test");
        assert_eq!(theme.resolve("pointer"), Some(cursor));
    }
    #[test]
    fn inheritance_token_matches_xcursor_semantics() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("index.theme");
        fs::write(&path, " Inherits=ignored\nInherits = ; , first;second\n").unwrap();
        assert_eq!(inherits(&path).as_deref(), Some("first"));
    }
}
