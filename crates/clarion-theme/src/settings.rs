// SPDX-License-Identifier: GPL-3.0-or-later
//! GTK/KDE theme selection and settings files.

use std::io;
use std::path::{Component, Path};

use clarion_xdg::files::read_text_bounded;
use clarion_xdg::{ini, PlatformDirs};
use clarion_xdg::Environment;

const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

pub fn gtk_value(environment: &Environment, section: &str, key: &str) -> Option<String> {
    let dirs = PlatformDirs::from_env(environment);
    for root in dirs.config_roots() {
        for version in ["gtk-4.0", "gtk-3.0"] {
            let Ok(text) =
                read_text_bounded(&root.join(version).join("settings.ini"), MAX_SETTINGS_BYTES)
            else {
                continue;
            };
            if let Some(value) = ini::value(&text, section, key) {
                return Some(value);
            }
        }
    }
    None
}

/// The icon theme the desktop selected: an explicit environment override, GTK
/// settings, then KDE's kdeglobals. `None` means the caller's fallback wins.
pub fn configured_icon_theme(environment: &Environment) -> Option<String> {
    if let Some(theme) = environment
        .get("GTK_ICON_THEME")
        .filter(|theme| single_component(theme))
    {
        return Some(theme.clone());
    }
    if let Some(theme) = gtk_value(environment, "Settings", "gtk-icon-theme-name") {
        if single_component(&theme) {
            return Some(theme);
        }
    }
    let dirs = PlatformDirs::from_env(environment);
    for root in dirs.config_roots() {
        let Ok(text) = read_text_bounded(&root.join("kdeglobals"), MAX_SETTINGS_BYTES) else {
            continue;
        };
        if let Some(theme) = ini::value(&text, "Theme", "Theme") {
            if single_component(&theme) {
                return Some(theme);
            }
        }
    }
    None
}

/// Write a GTK setting to both the 4.0 and 3.0 files, preserving other keys.
pub fn set_gtk_value(environment: &Environment, key: &str, value: &str) -> io::Result<()> {
    let dirs = PlatformDirs::from_env(environment);
    let config = dirs.config_home().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "an absolute HOME directory is required",
        )
    })?;
    for version in ["gtk-4.0", "gtk-3.0"] {
        ini::update(&config.join(version).join("settings.ini"), "Settings", key, value)?;
    }
    Ok(())
}

pub fn icon_theme_exists(environment: &Environment, name: &str) -> bool {
    if !single_component(name) {
        return false;
    }
    let dirs = PlatformDirs::from_env(environment);
    let mut roots = Vec::new();
    if let Some(home) = dirs.home() {
        roots.push(home.join(".icons"));
    }
    roots.extend(dirs.data_roots("icons"));
    roots.iter().any(|root| root.join(name).join("index.theme").is_file())
}

/// The light/dark counterpart of a theme name. A missing variant keeps the
/// installed name so the desktop never loses its icons.
pub fn variant(base: &str, dark: bool, exists: impl Fn(&str) -> bool) -> String {
    if dark {
        for suffix in ["-dark", "-Dark"] {
            if !base.ends_with(suffix) {
                let candidate = format!("{base}{suffix}");
                if exists(&candidate) {
                    return candidate;
                }
            }
        }
        base.to_owned()
    } else {
        for suffix in ["-dark", "-Dark"] {
            if let Some(light) = base.strip_suffix(suffix) {
                if exists(light) {
                    return light.to_owned();
                }
            }
        }
        base.to_owned()
    }
}

fn single_component(value: &str) -> bool {
    let mut components = Path::new(value).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn environment(root: &Path) -> Environment {
        [
            ("HOME".into(), root.to_string_lossy().into_owned()),
            (
                "XDG_CONFIG_HOME".into(),
                root.join("config").to_string_lossy().into_owned(),
            ),
        ]
        .into()
    }

    #[test]
    fn gtk_values_roundtrip_through_both_major_versions() {
        let root = tempfile::tempdir().unwrap();
        let env = environment(root.path());
        set_gtk_value(&env, "gtk-theme-name", "Adwaita-dark").unwrap();
        assert_eq!(
            gtk_value(&env, "Settings", "gtk-theme-name").as_deref(),
            Some("Adwaita-dark")
        );
        for version in ["gtk-4.0", "gtk-3.0"] {
            let path = root.path().join("config").join(version).join("settings.ini");
            assert!(fs::read_to_string(path).unwrap().contains("gtk-theme-name=Adwaita-dark"));
        }
    }

    #[test]
    fn kdeglobals_is_the_last_theme_source() {
        let root = tempfile::tempdir().unwrap();
        let env = environment(root.path());
        let config = root.path().join("config");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("kdeglobals"), "[Theme]\nTheme=Breeze\n").unwrap();
        assert_eq!(configured_icon_theme(&env).as_deref(), Some("Breeze"));
    }

    #[test]
    fn variants_flip_without_blanking_icons() {
        assert_eq!(variant("Adwaita", true, |name| name == "Adwaita-dark"), "Adwaita-dark");
        assert_eq!(variant("Adwaita-dark", false, |name| name == "Adwaita"), "Adwaita");
        assert_eq!(variant("Adwaita", true, |_| false), "Adwaita");
    }
}
