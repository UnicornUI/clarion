// SPDX-License-Identifier: GPL-3.0-or-later
//! Small section-aware ini editor used for GTK and KDE settings files.

use std::io;
use std::path::Path;

use crate::files::{read_text_bounded, write_atomic};

const MAX_INI_BYTES: u64 = 1024 * 1024;

pub fn value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines().map(str::trim) {
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            in_section = name.trim().eq_ignore_ascii_case(section);
            continue;
        }
        if !in_section || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim() == key {
            let value = value.trim().trim_matches(['"', '\'']).trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

/// Replace one key inside a section, preserving every other line. The section
/// is created at the end when it is missing.
pub fn set(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut current: Option<String> = None;
    let mut start = None;
    let mut end = None;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let Some(name) = trimmed
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        else {
            continue;
        };
        if current
            .as_deref()
            .is_some_and(|current| current.eq_ignore_ascii_case(section))
        {
            end = Some(index);
            break;
        }
        current = Some(name.trim().to_owned());
        if name.trim().eq_ignore_ascii_case(section) {
            start = Some(index);
        }
    }

    let Some(start) = start else {
        if !lines.is_empty() && lines.last().is_some_and(|line| !line.is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("[{section}]"));
        lines.push(format!("{key}={value}"));
        return finish(lines);
    };

    let end = end.unwrap_or(lines.len());
    let mut replaced = false;
    for line in &mut lines[start + 1..end] {
        let matches = line
            .split_once('=')
            .is_some_and(|(name, _)| name.trim() == key);
        if matches {
            *line = format!("{key}={value}");
            replaced = true;
        }
    }
    if !replaced {
        lines.insert(end, format!("{key}={value}"));
    }
    finish(lines)
}

fn finish(lines: Vec<String>) -> String {
    let mut text = lines.join("\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// Read, patch and atomically replace one ini file. A missing file starts from
/// an empty document; the parent directory is created on write.
pub fn update(path: &Path, section: &str, key: &str, value: &str) -> io::Result<()> {
    let existing = match read_text_bounded(path, MAX_INI_BYTES) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    write_atomic(path, set(&existing, section, key, value).as_bytes())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn reads_values_only_from_the_requested_section() {
        let text = "[Settings]\ngtk-theme-name=Adwaita\ngtk-icon-theme-name=\"Papirus\"\n\
                    [Other]\ngtk-theme-name=Wrong\n";
        assert_eq!(
            value(text, "Settings", "gtk-theme-name").as_deref(),
            Some("Adwaita")
        );
        assert_eq!(
            value(text, "Settings", "gtk-icon-theme-name").as_deref(),
            Some("Papirus")
        );
        assert_eq!(
            value(text, "Other", "gtk-theme-name").as_deref(),
            Some("Wrong")
        );
        assert_eq!(value(text, "Missing", "gtk-theme-name"), None);
    }

    #[test]
    fn replaces_keys_without_touching_other_lines() {
        let text = "# keep me\n[Settings]\ngtk-theme-name=Old\ngtk-icon-theme-name=Icons\n";
        let updated = set(text, "Settings", "gtk-theme-name", "New");
        assert_eq!(
            updated,
            "# keep me\n[Settings]\ngtk-theme-name=New\ngtk-icon-theme-name=Icons\n"
        );
    }

    #[test]
    fn inserts_missing_keys_and_sections() {
        let updated = set(
            "[Settings]\ngtk-theme-name=Old\n",
            "Settings",
            "gtk-cursor-theme-name",
            "Cursor",
        );
        assert_eq!(
            updated,
            "[Settings]\ngtk-theme-name=Old\ngtk-cursor-theme-name=Cursor\n"
        );
        let created = set("", "Settings", "gtk-theme-name", "Adwaita");
        assert_eq!(created, "[Settings]\ngtk-theme-name=Adwaita\n");
    }

    #[test]
    fn update_creates_parent_and_reads_back() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("gtk-3.0/settings.ini");
        update(&path, "Settings", "gtk-theme-name", "Adwaita").unwrap();
        update(&path, "Settings", "gtk-theme-name", "Papirus").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            value(&text, "Settings", "gtk-theme-name").as_deref(),
            Some("Papirus")
        );
    }
}
