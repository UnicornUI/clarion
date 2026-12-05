// SPDX-License-Identifier: GPL-3.0-or-later
//! App-id and window-id matching used by Dock, notifications, recent documents
//! and Spotlight.

use std::path::Path;

use crate::DesktopApp;

pub fn app_identifiers(id: &str) -> Vec<String> {
    let stem = id.trim_end_matches(".desktop").to_ascii_lowercase();
    let mut identifiers = vec![stem.clone()];
    if let Some(last) = stem.rsplit('-').next() {
        if last != stem && !last.is_empty() {
            identifiers.push(last.to_owned());
        }
    }
    if let Some(last) = stem.rsplit('.').next() {
        if last != stem && !last.is_empty() {
            identifiers.push(last.to_owned());
        }
    }
    identifiers
}

pub fn window_identifiers(app_id: &str) -> Vec<String> {
    let mut identifiers = Vec::new();
    let raw = app_id.to_ascii_lowercase();
    if raw.is_empty() {
        return identifiers;
    }
    identifiers.push(raw.clone());
    if let Some(last) = raw.rsplit('.').next() {
        if last != raw && !last.is_empty() {
            identifiers.push(last.to_owned());
        }
    }
    identifiers
}

/// Whether a running window belongs to a desktop entry. The entry may also
/// name a toolkit-specific WM class in `StartupWMClass`.
pub fn matches_window(
    window_app_id: Option<&str>,
    desktop_id: &str,
    startup_wm_class: Option<&str>,
) -> bool {
    let Some(window_app_id) = window_app_id.filter(|id| !id.is_empty()) else {
        return false;
    };
    let window = window_identifiers(window_app_id);
    let mut app = app_identifiers(desktop_id);
    if let Some(wm_class) = startup_wm_class.filter(|wm_class| !wm_class.is_empty()) {
        app.extend(app_identifiers(wm_class));
    }
    window
        .iter()
        .any(|window_id| app.iter().any(|app_id| app_id == window_id))
}

/// The identifiers one application answers to when an external record names
/// it. `strong` marks the identity of the program itself (desktop id, Exec, WM
/// class, Flatpak id); the display name is weak and may only match at a word
/// boundary, never as a suffix.
pub struct AppIdentity {
    candidates: Vec<(String, bool)>,
}

impl AppIdentity {
    pub fn for_app(app: &DesktopApp) -> Self {
        let mut candidates = Vec::new();
        push_values(&mut candidates, &app.id, false, true);
        push_values(&mut candidates, &app.name, false, false);
        if let Some(stem) = app.id.strip_suffix(".desktop") {
            push_values(&mut candidates, stem, false, true);
        }
        if let Some(stem) = app.desktop_file.file_stem() {
            push_values(&mut candidates, &stem.to_string_lossy(), false, true);
        }
        if let Some(exec) = app.exec.as_deref() {
            push_values(&mut candidates, exec, true, true);
        }
        if let Some(wm_class) = app.startup_wm_class.as_deref() {
            push_values(&mut candidates, wm_class, false, true);
        }
        if let Some(id) = app.flatpak_id.as_deref() {
            push_values(&mut candidates, id, false, true);
        }
        if let Some(id) = app.flatpak_renamed_from.as_deref() {
            push_values(&mut candidates, id, false, true);
        }
        Self { candidates }
    }

    /// Whether one recorded `name=… exec=…` pair names this app.
    ///
    /// The recorded command line is the better witness: it names the program
    /// that actually opened the file. The human name is only used when the
    /// command is a generic opener (`gio open`, a desktop portal), because
    /// otherwise the portal writes the *initiating* application's name beside
    /// another program's command.
    pub fn matches_recorded(&self, name: &str, exec: &str) -> bool {
        let mut recorded = identities(exec, true);
        if recorded.is_empty() {
            recorded = identities(name, false);
        }
        self.candidates.iter().any(|(candidate, strong)| {
            recorded
                .iter()
                .any(|recorded| same_app(candidate, recorded, *strong))
        })
    }

    /// Whether one of this application's identifiers names `key`.
    pub fn matches_key(&self, key: &str) -> bool {
        let key = normalize(key);
        self.candidates
            .iter()
            .any(|(candidate, _)| same_app(candidate, &key, true))
    }
}

fn push_values(candidates: &mut Vec<(String, bool)>, value: &str, exec: bool, strong: bool) {
    for identity in identities(value, exec) {
        push_candidate(candidates, identity, strong);
    }
}

fn push_candidate(candidates: &mut Vec<(String, bool)>, value: String, strong: bool) {
    if value.len() < 2 {
        return;
    }
    if let Some((_, known_strong)) = candidates.iter_mut().find(|(known, _)| *known == value) {
        *known_strong |= strong;
    } else {
        candidates.push((value, strong));
    }
}

/// The identifiers one desktop-entry or recent-list value records.
///
/// A plain field (a name, WM class or Flatpak id) is an identifier as a whole;
/// splitting it would turn `GNOME Network Displays` into the generic words
/// `gnome` and `displays`, which then match unrelated applications. An `exec`
/// value is a command line, so only its program and embedded reverse-DNS ids
/// count; wrapper programs (`flatpak`, shell, portals, `env`, the Electron
/// runtime) are skipped so they do not become shared identities.
fn identities(value: &str, exec: bool) -> Vec<String> {
    let mut out = Vec::new();
    let value = strip_outer_quotes(value.trim());
    if value.is_empty() {
        return out;
    }
    if !exec {
        for part in value.split(';') {
            push_identity(&mut out, part);
        }
        return out;
    }
    let mut command_done = false;
    for token in shell_words(value) {
        if let Some(command) = token.strip_prefix("--command=") {
            push_identity(&mut out, command);
            continue;
        }
        if token.starts_with('-') || token.contains('%') || token.contains('=') {
            continue;
        }
        if is_reverse_dns(&token) {
            push_identity(&mut out, &token);
        }
        if command_done {
            continue;
        }
        let Some(name) = Path::new(&token).file_name() else {
            continue;
        };
        let name = normalize(&name.to_string_lossy());
        if name.is_empty() {
            continue;
        }
        if GENERIC_PROGRAMS.contains(&name.as_str()) {
            command_done = !EXEC_WRAPPERS.contains(&name.as_str());
            continue;
        }
        out.push(name);
        command_done = true;
    }
    out
}

/// The executable names that never identify an application by themselves.
const GENERIC_PROGRAMS: &[&str] = &[
    "gio",
    "xdg-open",
    "flatpak",
    "snap",
    "env",
    "sh",
    "bash",
    "dash",
    "zsh",
    "electron",
    "node",
    "python",
    "python3",
    "java",
    "mono",
    "wine",
    "bwrap",
    "systemd-run",
    "firejail",
    "gamemoderun",
    "prime-run",
    "nohup",
    "setsid",
    "xdg-desktop-portal",
    "xdg-desktop-portal-gtk",
    "xdg-desktop-portal-gnome",
    "xdg-desktop-portal-kde",
    "kde-open",
    "kde-open5",
    "exo-open",
    "kioclient5",
];

/// Wrappers whose next positional word is still the real program.
const EXEC_WRAPPERS: &[&str] = &["env", "nohup", "setsid", "gamemoderun", "prime-run"];

/// A whole-value quote pair is GLib's shell quoting of a command line, not an
/// argument to one.
fn strip_outer_quotes(value: &str) -> &str {
    for quote in ['\'', '"'] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner.trim();
        }
    }
    value
}

/// A reverse-DNS id embedded in a command line, e.g. a Flatpak app id.
fn is_reverse_dns(value: &str) -> bool {
    let mut parts = value.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    if value.matches('.').count() < 2 || !first.chars().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    std::iter::once(first).chain(parts).all(|part| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    })
}

fn push_identity(out: &mut Vec<String>, value: &str) {
    let normalized = normalize(value);
    if !normalized.is_empty() {
        out.push(normalized);
    }
}

/// Lowercase and drop the characters that are never part of an app identity,
/// keeping the separators so `zed` remains a word of `zed-editor`.
fn normalize(value: &str) -> String {
    value
        .trim()
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The identity with every separator removed, so `cosmic-files` and
/// `cosmicfiles` compare equal.
fn packed(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
}

fn prefixed(long: &str, short: &str) -> bool {
    long.strip_prefix(short)
        .is_some_and(|rest| rest.starts_with(['-', '.', '_', ' ']))
}

/// The mirror of [`prefixed`]: `party` names `clash-party`, but only an
/// identifier strong enough to be the application's own name may use it, so
/// the display name `Files` never matches another program's `cosmic-files`.
fn suffixed(long: &str, short: &str) -> bool {
    long.strip_suffix(short)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with(['-', '.', '_', ' ']))
}

/// Whether two recorded identifiers name the same application. Equality and
/// separator-insensitive equality are strongest; a dotted identity also names
/// its own components (`org.gnome.Nautilus` ↔ `nautilus`); a word of a longer
/// name matches at a separator boundary (`zed` ↔ `zed-editor`).
fn same_app(a: &str, b: &str, allow_suffix: bool) -> bool {
    let a = normalize(a);
    let b = normalize(b);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b || packed(&a) == packed(&b) {
        return true;
    }
    if prefixed(&a, &b) || prefixed(&b, &a) {
        return true;
    }
    if allow_suffix && (suffixed(&a, &b) || suffixed(&b, &a)) {
        return true;
    }
    component_matches(&a, &b) || component_matches(&b, &a)
}

fn component_matches(dotted: &str, other: &str) -> bool {
    dotted
        .split('.')
        .map(normalize)
        .any(|part| part.chars().count() >= 4 && (part == other || packed(&part) == packed(other)))
}

/// A tiny shell-like splitter: desktop entries and the recent list quote
/// arguments, and the field codes are separate words.
fn shell_words(value: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in value.chars() {
        if escaped {
            current.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '"' | '\'' if quote == Some(c) => quote = None,
            '"' | '\'' if quote.is_none() => quote = Some(c),
            c if c.is_whitespace() && quote.is_none() => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_app_ids_match_desktop_file_shapes_across_compositors() {
        for (app_id, desktop_id) in [
            ("org.gnome.Nautilus", "org.gnome.Nautilus.desktop"),
            ("nautilus", "org.gnome.Nautilus.desktop"),
            ("foo", "subdir-foo.desktop"),
        ] {
            assert!(
                matches_window(Some(app_id), desktop_id, None),
                "{app_id} should resolve to {desktop_id}"
            );
        }
        assert!(!matches_window(
            Some("org.gnome.Nautilus"),
            "dolphin.desktop",
            None
        ));
        assert!(!matches_window(None, "dolphin.desktop", None));
    }

    #[test]
    fn startup_wm_class_matches_toolkit_specific_app_ids() {
        assert!(matches_window(
            Some("mihomo-party"),
            "clash-party.desktop",
            Some("mihomo-party")
        ));
        assert!(!matches_window(
            Some("other"),
            "clash-party.desktop",
            Some("mihomo-party")
        ));
    }

    #[test]
    fn identifiers_keep_component_tails() {
        assert_eq!(
            app_identifiers("org.gnome.Nautilus.desktop"),
            vec!["org.gnome.nautilus", "nautilus"]
        );
        assert_eq!(
            window_identifiers("org.gnome.Nautilus"),
            vec!["org.gnome.nautilus", "nautilus"]
        );
    }

    #[test]
    fn application_identities_match_the_names_glib_records() {
        let cases = [
            ("zed", "zed-editor", true),
            ("zed-editor", "zed", true),
            ("nautilus", "org.gnome.nautilus", true),
            ("org.gnome.nautilus", "nautilus", true),
            ("gimp", "gimp-2.10", true),
            ("pinta", "com.github.pintaproject.pinta", true),
            ("cosmic-files", "com.system76.cosmicfiles", true),
            ("code", "code", true),
            ("code", "codeblocks", false),
            ("clarion-shell", "gnome-shell", false),
            ("files", "org.gnome.nautilus", false),
            ("open", "org.gnome.nautilus", false),
        ];
        for (candidate, recorded, expected) in cases {
            assert_eq!(
                same_app(candidate, recorded, true),
                expected,
                "{candidate} vs {recorded}"
            );
        }
        assert!(same_app("clash-party", "party", true));
        assert!(same_app("mihomo-party", "party", true));
        assert!(!same_app("files", "cosmic-files", false));
        assert!(!same_app("gnome network displays", "displays", false));
    }

    #[test]
    fn recorded_commands_identify_the_program_not_the_initiator() {
        assert_eq!(identities("'feh --start-at %u'", true), vec!["feh"]);
        assert_eq!(
            identities(
                "'flatpak run --command=gnome-network-displays org.gnome.NetworkDisplays'",
                true
            ),
            vec!["gnome-network-displays", "org.gnome.networkdisplays"]
        );
        assert_eq!(
            identities("GNOME Network Displays", false),
            vec!["gnome network displays"]
        );
    }
}
