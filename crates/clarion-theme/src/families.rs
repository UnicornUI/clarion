// SPDX-License-Identifier: GPL-3.0-or-later
//! Installed theme discovery and light/dark family grouping.

use std::collections::BTreeSet;
use std::path::PathBuf;

use clarion_xdg::{Environment, PlatformDirs};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeFamily {
    pub name: String,
    pub light: Option<String>,
    pub dark: Option<String>,
}

impl ThemeFamily {
    pub fn variant(&self, dark: bool) -> String {
        if dark {
            self.dark
                .clone()
                .or_else(|| self.light.clone())
                .unwrap_or_else(|| self.name.clone())
        } else {
            self.light
                .clone()
                .or_else(|| self.dark.clone())
                .unwrap_or_else(|| self.name.clone())
        }
    }
}

pub fn system_themes(environment: &Environment, current: &str) -> Vec<String> {
    let mut themes = BTreeSet::new();
    for root in roots(environment, "themes") {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if !path.join("gtk-3.0").is_dir() && !path.join("gtk-4.0").is_dir() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                themes.insert(name.to_owned());
            }
        }
    }
    if !current.is_empty() {
        themes.insert(current.to_owned());
    }
    themes.into_iter().collect()
}

pub fn icon_themes(environment: &Environment, current: &str) -> Vec<String> {
    let mut themes = BTreeSet::new();
    for root in roots(environment, "icons") {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.join("index.theme").is_file() {
                if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                    themes.insert(name.to_owned());
                }
            }
        }
    }
    if !current.is_empty() {
        themes.insert(current.to_owned());
    }
    themes.into_iter().collect()
}

pub fn cursor_themes(environment: &Environment, current: &str) -> Vec<String> {
    let mut themes = BTreeSet::new();
    for root in roots(environment, "icons") {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.join("cursors").is_dir() {
                if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                    themes.insert(name.to_owned());
                }
            }
        }
    }
    if !current.is_empty() {
        themes.insert(current.to_owned());
    }
    themes.into_iter().collect()
}

pub fn families(names: Vec<String>, require_variant: bool) -> Vec<ThemeFamily> {
    let mut map: std::collections::BTreeMap<
        String,
        (Option<String>, Option<String>, Option<String>, Option<String>),
    > = std::collections::BTreeMap::new();
    for name in names {
        let lower = name.to_lowercase();
        let (key, kind) = if let Some(stem) = lower.strip_suffix("-dark") {
            (stem.to_owned(), 2)
        } else if let Some(stem) = lower.strip_suffix("_dark") {
            (stem.to_owned(), 2)
        } else if let Some(stem) = lower.strip_suffix("-light") {
            (stem.to_owned(), 1)
        } else if let Some(stem) = lower.strip_suffix("_light") {
            (stem.to_owned(), 1)
        } else {
            (lower.clone(), 0)
        };
        let entry = map.entry(key).or_default();
        match kind {
            0 => entry.0 = Some(name),
            1 => {
                entry.1 = Some(name.clone());
                if entry.3.is_none() {
                    entry.3 = Some(name[..name.len() - 6].to_owned());
                }
            }
            2 => {
                entry.2 = Some(name.clone());
                if entry.3.is_none() {
                    entry.3 = Some(name[..name.len() - 5].to_owned());
                }
            }
            _ => {}
        }
    }
    let mut families = map
        .into_iter()
        .filter_map(|(key, (base, light, dark, stem))| {
            let has_variant = light.is_some() || dark.is_some();
            if require_variant && !has_variant {
                return None;
            }
            let name = base
                .clone()
                .or(stem)
                .unwrap_or_else(|| key.clone())
                .trim()
                .to_owned();
            let light = light.or(base);
            Some(ThemeFamily { name, light, dark })
        })
        .collect::<Vec<_>>();
    families.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    families.dedup_by(|left, right| left.name.eq_ignore_ascii_case(&right.name));
    families
}

pub fn family_for(current: &str, families: &[ThemeFamily]) -> String {
    if current.is_empty() {
        return String::new();
    }
    families
        .iter()
        .find(|family| {
            family.name.eq_ignore_ascii_case(current)
                || family
                    .light
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case(current))
                || family
                    .dark
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case(current))
        })
        .map(|family| family.name.clone())
        .unwrap_or_else(|| current.to_owned())
}

fn roots(environment: &Environment, leaf: &str) -> Vec<PathBuf> {
    let dirs = PlatformDirs::from_env(environment);
    let mut roots = Vec::new();
    if let Some(home) = dirs.home() {
        if leaf == "icons" {
            roots.push(home.join(".icons"));
        }
        if leaf == "themes" {
            roots.push(home.join(".themes"));
        }
    }
    roots.extend(dirs.data_roots(leaf));
    let mut seen = std::collections::HashSet::new();
    roots.retain(|path| seen.insert(path.clone()));
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        vec![
            "Adwaita".to_owned(),
            "Adwaita-dark".to_owned(),
            "Plain".to_owned(),
            "Colloid-Light".to_owned(),
            "Colloid-Dark".to_owned(),
            "Papirus".to_owned(),
        ]
    }

    #[test]
    fn families_require_variants_and_resolve_dark_and_light() {
        let filtered = families(names(), true);
        let listed = filtered
            .iter()
            .map(|family| family.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(listed, ["Adwaita", "Colloid"]);
        let adwaita = filtered.iter().find(|family| family.name == "Adwaita").unwrap();
        assert_eq!(adwaita.variant(true), "Adwaita-dark");
        assert_eq!(adwaita.variant(false), "Adwaita");
        let colloid = filtered.iter().find(|family| family.name == "Colloid").unwrap();
        assert_eq!(colloid.variant(true), "Colloid-Dark");
        assert_eq!(colloid.variant(false), "Colloid-Light");
        assert_eq!(family_for("Adwaita-dark", &filtered), "Adwaita");
        assert_eq!(family_for("Colloid-Light", &filtered), "Colloid");
        assert_eq!(family_for("Unknown", &filtered), "Unknown");
        assert!(families(names(), false).iter().any(|family| family.name == "Plain"));
    }
}
