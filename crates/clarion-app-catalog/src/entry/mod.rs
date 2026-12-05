// SPDX-License-Identifier: GPL-3.0-or-later
//! Desktop Entry parsing, desktop ids and application-directory discovery.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use clarion_xdg::Environment;
use walkdir::WalkDir;

#[derive(Clone, Debug, Default)]
pub struct DesktopEntry {
    groups: Vec<Group>,
}

#[derive(Clone, Debug, Default)]
pub struct Group {
    name: String,
    values: Vec<(String, String)>,
}

impl Group {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    pub fn values(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    pub fn localized(&self, key: &str, locales: &[String]) -> Option<&str> {
        for locale in locales {
            if let Some(value) = self.get(&format!("{key}[{locale}]")) {
                return Some(value);
            }
        }
        self.get(key)
    }
}

impl DesktopEntry {
    pub fn parse(text: &str) -> Self {
        let mut groups: Vec<Group> = Vec::new();
        let mut current: Option<Group> = None;
        for raw in text.trim_start_matches('\u{feff}').lines() {
            let line = raw.trim();
            if let Some(name) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                if let Some(group) = current.take() {
                    groups.push(group);
                }
                current = Some(Group {
                    name: name.trim().to_owned(),
                    values: Vec::new(),
                });
                continue;
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some(group) = current.as_mut() else {
                continue;
            };
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            group.values.push((key.to_owned(), unescape(value)));
        }
        if let Some(group) = current {
            groups.push(group);
        }
        Self { groups }
    }

    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|group| group.name == name)
    }

    pub fn base(&self) -> Option<&Group> {
        self.group("Desktop Entry")
    }

    /// The base group as a key/value map, ignoring localized keys. This is the
    /// shape the recent-document and polkit readers need.
    pub fn base_map(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        if let Some(group) = self.base() {
            for (key, value) in group.values() {
                if key.ends_with(']') {
                    continue;
                }
                map.entry(key.to_owned())
                    .or_insert_with(|| value.to_owned());
            }
        }
        map
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DesktopId(String);

impl DesktopId {
    pub fn parse(value: &str) -> Option<Self> {
        if value.is_empty()
            || !value.ends_with(".desktop")
            || value == ".desktop"
            || value.contains('/')
            || value.contains('\\')
            || value.contains('\0')
        {
            return None;
        }
        Some(Self(value.to_owned()))
    }

    pub fn from_relative_path(path: &Path) -> Option<Self> {
        let relative = path.to_string_lossy();
        Self::parse(&relative.replace('/', "-"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn stem(&self) -> &str {
        self.0.strip_suffix(".desktop").unwrap_or(&self.0)
    }
}

impl std::fmt::Display for DesktopId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Find a desktop file by the id GIO reports. Nested directories fold their
/// separator into a hyphen, so `applications/foo/bar.desktop` becomes
/// `foo-bar.desktop`.
pub fn find(id: &DesktopId, applications_dirs: &[PathBuf]) -> Option<PathBuf> {
    for applications in applications_dirs {
        let direct = applications.join(id.as_str());
        if direct.is_file() {
            return Some(direct);
        }
        let mut pending = vec![(applications.clone(), String::new())];
        while let Some((directory, prefix)) = pending.pop() {
            let Ok(entries) = fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let name = entry.file_name().to_string_lossy().into_owned();
                if file_type.is_dir() {
                    pending.push((entry.path(), format!("{prefix}{name}-")));
                } else if format!("{prefix}{name}") == id.as_str() {
                    return Some(entry.path());
                }
            }
        }
    }
    None
}

/// All desktop files below one applications directory, sorted by path.
pub fn scan_root(applications: &Path) -> Vec<(DesktopId, PathBuf)> {
    let mut files: Vec<PathBuf> = WalkDir::new(applications)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| !entry.file_type().is_dir())
        .map(|entry| entry.into_path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "desktop")
        })
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|path| {
            let relative = path.strip_prefix(applications).ok()?;
            let id = DesktopId::from_relative_path(relative)?;
            Some((id, path))
        })
        .collect()
}

pub fn scan(applications_dirs: &[PathBuf]) -> Vec<(DesktopId, PathBuf)> {
    applications_dirs
        .iter()
        .flat_map(|directory| scan_root(directory))
        .collect()
}

pub fn locale_candidates(environment: &Environment) -> Vec<String> {
    let raw = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|key| environment.get(*key).filter(|value| !value.is_empty()))
        .map(String::as_str)
        .unwrap_or_default();
    let (base, modifier) = raw
        .split_once('@')
        .map_or((raw, None), |(base, modifier)| (base, Some(modifier)));
    let base = base.split('.').next().unwrap_or_default();
    let language = base.split('_').next().unwrap_or_default();
    let mut locales = Vec::new();
    if let Some(modifier) = modifier.filter(|modifier| !modifier.is_empty()) {
        locales.push(format!("{base}@{modifier}"));
    }
    locales.push(base.to_owned());
    if let Some(modifier) = modifier.filter(|modifier| !modifier.is_empty()) {
        locales.push(format!("{language}@{modifier}"));
    }
    locales.push(language.to_owned());
    let mut seen = HashSet::new();
    locales.retain(|locale| !locale.is_empty() && seen.insert(locale.clone()));
    locales
}

pub fn unescape(value: &str) -> String {
    let mut chars = value.chars().peekable();
    let mut output = String::with_capacity(value.len());
    while let Some(character) = chars.next() {
        if character == '\\' {
            let escaped = match chars.peek() {
                Some('s') => Some(' '),
                Some('n') => Some('\n'),
                Some('t') => Some('\t'),
                Some('r') => Some('\r'),
                Some('\\') => Some('\\'),
                _ => None,
            };
            if let Some(escaped) = escaped {
                chars.next();
                output.push(escaped);
                continue;
            }
        }
        output.push(character);
    }
    output
}

pub fn string_list(value: &str) -> Vec<String> {
    value
        .split(';')
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn exec_words(value: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut token = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        match character {
            '\0' | '\n' | '\r' => return None,
            '\\' => {
                token.push(chars.next()?);
                started = true;
            }
            '"' => {
                quoted = !quoted;
                started = true;
            }
            ' ' | '\t' if !quoted => {
                if started {
                    words.push(std::mem::take(&mut token));
                }
                started = false;
            }
            _ => {
                token.push(character);
                started = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if started {
        words.push(token);
    }
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_values_and_localized_keys_are_preserved() {
        let entry = DesktopEntry::parse(
            "[Desktop Entry]\nName=Files\nName[zh_CN]=文件\nExec=nautilus %U\n\
             Actions=newwin;\n[Desktop Action newwin]\nName=New Window\nExec=nautilus --new-window\n",
        );
        let base = entry.base().unwrap();
        assert_eq!(base.get("Name"), Some("Files"));
        assert_eq!(base.localized("Name", &["zh_CN".into()]), Some("文件"));
        assert_eq!(
            entry.group("Desktop Action newwin").unwrap().get("Name"),
            Some("New Window")
        );
        let map = entry.base_map();
        assert_eq!(map.get("Name").map(String::as_str), Some("Files"));
        assert!(!map.contains_key("Name[zh_CN]"));
    }

    #[test]
    fn unescape_and_exec_words_match_desktop_entry_rules() {
        assert_eq!(unescape("Read\\sme"), "Read me");
        assert_eq!(
            exec_words("app --flag \"two words\""),
            Some(vec!["app".into(), "--flag".into(), "two words".into()])
        );
        assert_eq!(exec_words("app \"unterminated"), None);
        assert_eq!(exec_words("app\nbad"), None);
    }

    #[test]
    fn desktop_ids_fold_nested_directories_and_validate() {
        assert_eq!(
            DesktopId::from_relative_path(Path::new("nested/app.desktop"))
                .unwrap()
                .as_str(),
            "nested-app.desktop"
        );
        assert!(DesktopId::parse("../app.desktop").is_none());
        assert!(DesktopId::parse("app").is_none());
    }

    #[test]
    fn finds_direct_and_nested_desktop_files() {
        let root = tempfile::tempdir().unwrap();
        let applications = root.path().join("applications");
        fs::create_dir_all(applications.join("nested")).unwrap();
        fs::write(applications.join("direct.desktop"), b"[Desktop Entry]\n").unwrap();
        fs::write(
            applications.join("nested/app.desktop"),
            b"[Desktop Entry]\n",
        )
        .unwrap();
        assert_eq!(
            find(
                &DesktopId::parse("direct.desktop").unwrap(),
                std::slice::from_ref(&applications)
            ),
            Some(applications.join("direct.desktop"))
        );
        assert_eq!(
            find(
                &DesktopId::parse("nested-app.desktop").unwrap(),
                std::slice::from_ref(&applications)
            ),
            Some(applications.join("nested/app.desktop"))
        );
    }

    #[test]
    fn scans_roots_in_path_order() {
        let root = tempfile::tempdir().unwrap();
        let applications = root.path().join("applications");
        fs::create_dir_all(applications.join("sub")).unwrap();
        fs::write(applications.join("b.desktop"), b"").unwrap();
        fs::write(applications.join("a.desktop"), b"").unwrap();
        fs::write(applications.join("sub/c.desktop"), b"").unwrap();
        let ids: Vec<String> = scan_root(&applications)
            .into_iter()
            .map(|(id, _)| id.as_str().to_owned())
            .collect();
        assert_eq!(ids, vec!["a.desktop", "b.desktop", "sub-c.desktop"]);
    }

    #[test]
    fn locale_candidates_follow_the_environment_chain() {
        let environment: Environment = [("LANG".into(), "zh_CN.UTF-8".into())].into();
        assert_eq!(locale_candidates(&environment), vec!["zh_CN", "zh"]);
        let environment: Environment = [("LC_ALL".into(), "sr_RS@latin".into())].into();
        assert_eq!(
            locale_candidates(&environment),
            vec!["sr_RS@latin", "sr_RS", "sr@latin", "sr"]
        );
    }
}
