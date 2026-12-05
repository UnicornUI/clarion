// SPDX-License-Identifier: GPL-3.0-or-later
//! Toolkit-independent XDG application catalog for the native Clarion Shell.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::entry::{exec_words, locale_candidates, string_list, DesktopEntry};

pub mod cache;
pub mod entry;
pub mod identity;
#[cfg(feature = "recent")]
pub mod recent;

pub type CatalogEnvironment = HashMap<String, String>;
const MAX_DESKTOP_BYTES: u64 = 1024 * 1024;

/// Stable semantic application groups; presentation belongs to the Shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AppCategory {
    Utilities,
    ProductivityFinance,
    Social,
    Creativity,
    InformationReading,
    Entertainment,
    Other,
}

impl AppCategory {
    pub const ALL: [Self; 7] = [
        Self::Utilities,
        Self::ProductivityFinance,
        Self::Social,
        Self::Creativity,
        Self::InformationReading,
        Self::Entertainment,
        Self::Other,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Utilities => "utilities",
            Self::ProductivityFinance => "productivity_finance",
            Self::Social => "social",
            Self::Creativity => "creativity",
            Self::InformationReading => "information_reading",
            Self::Entertainment => "entertainment",
            Self::Other => "other",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Utilities => "工具",
            Self::ProductivityFinance => "生产力与财务",
            Self::Social => "社交",
            Self::Creativity => "创意",
            Self::InformationReading => "信息与阅读",
            Self::Entertainment => "娱乐",
            Self::Other => "其他",
        }
    }

    /// Specific secondary categories take precedence over broad XDG groups.
    pub fn from_xdg(categories: &[String]) -> Self {
        let has = |names: &[&str]| {
            categories
                .iter()
                .any(|category| names.contains(&category.as_str()))
        };
        if has(&["Game", "Player", "TV", "Amusement"]) {
            Self::Entertainment
        } else if has(&[
            "AudioVideoEditing",
            "AudioEditing",
            "VideoEditing",
            "Recorder",
            "Sequencer",
            "Midi",
            "Mixer",
            "Music",
            "Graphics",
            "Photography",
            "Publishing",
            "2DGraphics",
            "3DGraphics",
            "RasterGraphics",
            "VectorGraphics",
        ]) {
            Self::Creativity
        } else if has(&[
            "WebBrowser",
            "News",
            "Feed",
            "Education",
            "Science",
            "Dictionary",
            "Documentation",
            "Viewer",
        ]) {
            Self::InformationReading
        } else if has(&[
            "InstantMessaging",
            "Chat",
            "Email",
            "IRCClient",
            "Telephony",
            "VideoConference",
        ]) {
            Self::Social
        } else if has(&[
            "Office",
            "Finance",
            "Calendar",
            "ContactManagement",
            "ProjectManagement",
            "Spreadsheet",
            "WordProcessor",
            "Presentation",
            "Database",
        ]) {
            Self::ProductivityFinance
        } else if has(&["AudioVideo", "Audio", "Video"]) {
            Self::Creativity
        } else if has(&["Network"]) {
            Self::Social
        } else if has(&["Utility", "System", "Settings", "Development"]) {
            Self::Utilities
        } else {
            Self::Other
        }
    }
}

/// A launchable application. `desktop_file` is passed literally to GIO by launch.rs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DesktopApp {
    pub id: String,
    pub name: String,
    pub description: String,
    pub generic_name: String,
    pub desktop_file: PathBuf,
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
    pub category: AppCategory,
    pub icon_name: Option<String>,
    /// The Wayland/X11 app id the application sets on its windows, when its
    /// desktop entry declares one. Compositors report this instead of the
    /// desktop file id for some toolkits (Electron, KDE).
    pub startup_wm_class: Option<String>,
    /// Raw `Exec` command from the base group, kept for identity matching.
    pub exec: Option<String>,
    /// Flatpak application id declared by `X-Flatpak`.
    pub flatpak_id: Option<String>,
    /// Previous Flatpak application id declared by `X-Flatpak-RenamedFrom`.
    pub flatpak_renamed_from: Option<String>,
    /// Lowercase MIME types this application claims in its desktop entry.
    pub mime_types: Vec<String>,
    /// Reusable `[Desktop Action ...]` entries referenced by `Actions=`.
    pub actions: Vec<DesktopAction>,
}

impl DesktopApp {
    /// The program token of this entry's `Exec=`, with `env` wrappers and
    /// field codes ignored. Callers that resolve a process by executable name
    /// should use this instead of re-parsing the raw command.
    pub fn exec_program(&self) -> Option<String> {
        self.exec.as_deref().and_then(exec_program)
    }
}

/// One executable entry from a desktop file's `Actions=` list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopAction {
    /// Action identifier used in `Actions=` and `[Desktop Action ...]`.
    pub id: String,
    /// Localized `Name` of the action group.
    pub name: String,
    /// Raw `Exec` line, expanded when the action is launched.
    pub exec: String,
    /// Optional icon name from the action group.
    pub icon: Option<String>,
}

/// An immutable snapshot; reload off the UI thread and replace the whole catalog.
#[derive(Clone, Debug, Default)]
pub struct AppCatalog {
    apps: Vec<DesktopApp>,
    by_id: HashMap<String, usize>,
    search_texts: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CachedEntry {
    pub stamp: clarion_xdg::cache::SourceStamp,
    /// `None` is a deterministic filter result (hidden, non-application,
    /// invalid or otherwise skippable without consulting PATH).
    pub app: Option<DesktopApp>,
}

fn cache_skip(entries: &mut Vec<CachedEntry>, stamp: Option<&clarion_xdg::cache::SourceStamp>) {
    if let Some(stamp) = stamp {
        entries.push(CachedEntry {
            stamp: stamp.clone(),
            app: None,
        });
    }
}

impl AppCatalog {
    pub fn load(environment: &CatalogEnvironment) -> anyhow::Result<Self> {
        let mut entries = Vec::new();
        let mut skipped = Vec::new();
        Self::load_with_reuse(
            environment,
            &HashMap::new(),
            &HashMap::new(),
            &mut entries,
            &mut skipped,
        )
    }

    pub(crate) fn load_with_reuse(
        environment: &CatalogEnvironment,
        cached: &HashMap<PathBuf, CachedEntry>,
        stamps: &HashMap<PathBuf, clarion_xdg::cache::SourceStamp>,
        entries: &mut Vec<CachedEntry>,
        skipped: &mut Vec<clarion_xdg::cache::SourceStamp>,
    ) -> anyhow::Result<Self> {
        let desktops = environment
            .get("XDG_CURRENT_DESKTOP")
            .map(String::as_str)
            .unwrap_or("clarion")
            .split(':')
            .collect::<HashSet<_>>();
        let locales = locale_candidates(environment);
        let mut seen = HashSet::new();
        let mut executables = ExecutableCache::new(environment);
        let mut apps = Vec::new();
        for root in data_roots(environment) {
            let directory = root.join("applications");
            let mut files = WalkDir::new(&directory)
                .follow_links(false)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|entry| !entry.file_type().is_dir())
                .map(|entry| entry.into_path())
                .filter(|path| {
                    path.extension()
                        .is_some_and(|extension| extension == "desktop")
                })
                .collect::<Vec<_>>();
            files.sort();
            for path in files {
                let Some(relative) = path.strip_prefix(&directory).ok().and_then(Path::to_str)
                else {
                    continue;
                };
                let id = relative.replace('/', "-");
                let stamp = stamps.get(&path);
                // User overrides mask lower-priority entries even if reading or
                // validation subsequently fails (Hidden/NoDisplay/TryExec included).
                if !seen.insert(id.clone()) {
                    if let Some(stamp) = stamp {
                        skipped.push(stamp.clone());
                    }
                    continue;
                }
                if let Some(entry) = cached.get(&path) {
                    if stamps.get(&path) == Some(&entry.stamp) {
                        if let Some(app) = entry.app.clone() {
                            entries.push(CachedEntry {
                                stamp: entry.stamp.clone(),
                                app: Some(app.clone()),
                            });
                            apps.push(app);
                        } else {
                            entries.push(entry.clone());
                        }
                        continue;
                    }
                }
                let Some(source) = read_desktop(&path) else {
                    if let Some(stamp) = stamp {
                        skipped.push(stamp.clone());
                    }
                    continue;
                };
                let entry = DesktopEntry::parse(&source);
                let Some(base) = entry.base() else {
                    cache_skip(entries, stamp);
                    continue;
                };
                if base.get("Type") != Some("Application")
                    || base.get("Hidden").is_some_and(|value| value == "true")
                    || base.get("NoDisplay").is_some_and(|value| value == "true")
                {
                    cache_skip(entries, stamp);
                    continue;
                }
                let only = string_list(base.get("OnlyShowIn").unwrap_or_default());
                let not = string_list(base.get("NotShowIn").unwrap_or_default());
                if (!only.is_empty()
                    && !only
                        .iter()
                        .any(|desktop| desktops.contains(desktop.as_str())))
                    || not
                        .iter()
                        .any(|desktop| desktops.contains(desktop.as_str()))
                {
                    cache_skip(entries, stamp);
                    continue;
                }
                let dbus = base
                    .get("DBusActivatable")
                    .is_some_and(|value| value == "true");
                let exec = base.get("Exec").unwrap_or_default();
                if !dbus && exec.trim().is_empty() {
                    cache_skip(entries, stamp);
                    continue;
                }
                if !dbus && !executables.exec_available(exec) {
                    continue;
                }
                if base
                    .get("TryExec")
                    .is_some_and(|exec| !executables.exists(exec, None))
                {
                    continue;
                }
                let localized = |key| base.localized(key, &locales).unwrap_or_default().to_owned();
                let name = localized("Name");
                if name.is_empty() {
                    continue;
                }
                let categories = string_list(base.get("Categories").unwrap_or_default());
                let icon_name = base
                    .get("Icon")
                    .filter(|icon| !icon.is_empty())
                    .map(str::to_owned);
                let startup_wm_class = base
                    .get("StartupWMClass")
                    .map(|class| class.trim())
                    .filter(|class| !class.is_empty())
                    .map(str::to_owned);
                let exec_command = base
                    .get("Exec")
                    .map(|exec| exec.trim())
                    .filter(|exec| !exec.is_empty())
                    .map(str::to_owned);
                let flatpak_id = base
                    .get("X-Flatpak")
                    .map(|id| id.trim())
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned);
                let flatpak_renamed_from = base
                    .get("X-Flatpak-RenamedFrom")
                    .map(|id| id.trim())
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned);
                let mut seen_mimes = HashSet::new();
                let mime_types = string_list(base.get("MimeType").unwrap_or_default())
                    .into_iter()
                    .map(|mime| mime.trim().to_ascii_lowercase())
                    .filter(|mime| {
                        !mime.is_empty()
                            && mime.len() <= 256
                            && mime.contains('/')
                            && !mime.chars().any(char::is_whitespace)
                    })
                    .filter(|mime| seen_mimes.insert(mime.clone()))
                    .take(128)
                    .collect();
                let actions: Vec<DesktopAction> = parse_desktop_actions(&source, &locales)
                    .into_iter()
                    .filter(|action| executables.exec_available(&action.exec))
                    .take(16)
                    .collect();
                let app = DesktopApp {
                    id,
                    name,
                    description: localized("Comment"),
                    generic_name: localized("GenericName"),
                    desktop_file: path,
                    keywords: string_list(&localized("Keywords")),
                    category: AppCategory::from_xdg(&categories),
                    categories,
                    icon_name,
                    startup_wm_class,
                    exec: exec_command,
                    flatpak_id,
                    flatpak_renamed_from,
                    mime_types,
                    actions,
                };
                if let Some(stamp) = stamp {
                    entries.push(CachedEntry {
                        stamp: stamp.clone(),
                        app: Some(app.clone()),
                    });
                }
                apps.push(app);
            }
        }
        apps.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(Self::from_apps(apps))
    }

    pub(crate) fn from_apps(mut apps: Vec<DesktopApp>) -> Self {
        apps.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        let by_id = apps
            .iter()
            .enumerate()
            .map(|(index, app)| (app.id.clone(), index))
            .collect();
        let search_texts = apps
            .iter()
            .map(|app| {
                format!(
                    "{} {} {} {}",
                    app.name,
                    app.generic_name,
                    app.description,
                    app.keywords.join(" ")
                )
                .to_lowercase()
            })
            .collect();
        Self {
            apps,
            by_id,
            search_texts,
        }
    }

    pub fn apps(&self) -> &[DesktopApp] {
        &self.apps
    }

    /// The installed application whose `Exec=` names this program. Polkit
    /// resolves the requesting process by executable name, so this avoids a
    /// second applications scan and shares the catalog's parse rules.
    pub fn app_for_exec(&self, exec_name: &str) -> Option<&DesktopApp> {
        self.apps.iter().find(|app| {
            app.exec
                .as_deref()
                .and_then(exec_program)
                .is_some_and(|program| program == exec_name)
        })
    }

    pub fn get(&self, id: &str) -> Option<&DesktopApp> {
        self.by_id.get(id).map(|&index| &self.apps[index])
    }

    /// Match a compositor window's app id to an installed application.
    pub fn app_for_window(&self, app_id: &str) -> Option<&DesktopApp> {
        if app_id.is_empty() {
            return None;
        }
        self.apps.iter().find(|app| {
            identity::matches_window(Some(app_id), &app.id, app.startup_wm_class.as_deref())
        })
    }

    /// The stable icon name for a window's application. The current theme
    /// resolves this name to a file at presentation time.
    pub fn icon_name_for_window(&self, app_id: &str) -> Option<&str> {
        self.app_for_window(app_id)
            .and_then(|app| app.icon_name.as_deref())
    }

    /// Every whitespace-separated term must occur in localized app metadata.
    pub fn search(&self, query: &str) -> Vec<&DesktopApp> {
        let lowered = query.to_lowercase();
        let terms = lowered.split_whitespace().collect::<Vec<_>>();
        self.apps
            .iter()
            .zip(&self.search_texts)
            .filter(|(_, text)| terms.iter().all(|term| text.contains(term)))
            .map(|(app, _)| app)
            .collect()
    }

    pub fn suggested(&self, recent_ids: &[String], limit: usize) -> Vec<&DesktopApp> {
        let mut seen = HashSet::new();
        recent_ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| seen.insert(*id))
            .filter_map(|id| self.get(id))
            .take(limit)
            .collect()
    }
}

pub(crate) fn data_roots(environment: &CatalogEnvironment) -> Vec<PathBuf> {
    clarion_xdg::PlatformDirs::from_env(environment).data_roots("")
}

#[cfg(test)]
thread_local! {
    static DESKTOP_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn desktop_reads() -> usize {
    DESKTOP_READS.with(std::cell::Cell::get)
}

pub fn read_desktop(path: &Path) -> Option<String> {
    #[cfg(test)]
    DESKTOP_READS.with(|reads| reads.set(reads.get() + 1));
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_DESKTOP_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_DESKTOP_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_DESKTOP_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn exec_program(exec: &str) -> Option<String> {
    let tokens = exec_words(exec)?;
    let mut tokens = tokens.iter();
    let mut program = tokens.next()?;
    if program == "env" {
        program = tokens.find(|token| !token.contains('='))?;
    }
    let name = Path::new(program).file_name()?.to_str()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Reusable desktop actions in the order declared by the entry's `Actions=`.
pub fn parse_desktop_actions(source: &str, locales: &[String]) -> Vec<DesktopAction> {
    let entry = DesktopEntry::parse(source);
    let Some(base) = entry.base() else {
        return Vec::new();
    };
    let actions = string_list(base.get("Actions").unwrap_or_default());
    let mut seen = HashSet::new();
    actions
        .into_iter()
        .filter(|id| !id.is_empty() && id.len() <= 128 && seen.insert(id.clone()))
        .filter_map(|id| {
            let group = entry.group(&format!("Desktop Action {id}"))?;
            if group.get("Hidden").is_some_and(|value| value == "true") {
                return None;
            }
            let exec = group.get("Exec").map(str::trim).unwrap_or("");
            if exec.is_empty() || exec_words(exec).is_none() {
                return None;
            }
            let name = group.localized("Name", locales).unwrap_or_default().trim();
            let name = if name.is_empty() {
                id.clone()
            } else {
                name.to_owned()
            };
            let icon = group
                .get("Icon")
                .map(str::trim)
                .filter(|icon| !icon.is_empty())
                .map(str::to_owned);
            Some(DesktopAction {
                id,
                name,
                exec: exec.to_owned(),
                icon,
            })
        })
        .collect()
}

struct ExecutableCache<'a> {
    environment: &'a CatalogEnvironment,
    exists: HashMap<(String, String), bool>,
}

impl<'a> ExecutableCache<'a> {
    fn new(environment: &'a CatalogEnvironment) -> Self {
        Self {
            environment,
            exists: HashMap::new(),
        }
    }

    fn exists(&mut self, executable: &str, search_path: Option<&str>) -> bool {
        let path = search_path.unwrap_or_else(|| {
            self.environment
                .get("PATH")
                .map(String::as_str)
                .unwrap_or("/usr/bin:/bin")
        });
        let key = (path.to_owned(), executable.to_owned());
        *self.exists.entry(key).or_insert_with(|| {
            if executable.is_empty() {
                return false;
            }
            // Relative programs and field codes require GIO's working directory
            // and expansion context; they cannot prove an application is absent.
            if executable.contains('%')
                || (executable.contains('/') && !Path::new(executable).is_absolute())
            {
                return true;
            }
            if Path::new(executable).is_absolute() {
                return executable_file(Path::new(executable));
            }
            let mut uncertain = false;
            for directory in path.split(':') {
                if !Path::new(directory).is_absolute() {
                    uncertain = true;
                } else if executable_file(&Path::new(directory).join(executable)) {
                    return true;
                }
            }
            uncertain
        })
    }

    fn exec_available(&mut self, exec: &str) -> bool {
        let Some(words) = exec_words(exec) else {
            return true;
        };
        let Some(program) = words.first() else {
            return true;
        };
        if !self.exists(program, None) {
            return false;
        }
        if Path::new(program)
            .file_name()
            .is_none_or(|name| name != "env")
        {
            return true;
        }
        let mut path = self
            .environment
            .get("PATH")
            .map(String::as_str)
            .unwrap_or("/usr/bin:/bin")
            .to_owned();
        let mut index = 1;
        while let Some(word) = words.get(index) {
            if word == "--" {
                index += 1;
                break;
            }
            if environment_assignment(word) {
                if let Some(value) = word.strip_prefix("PATH=") {
                    path = value.to_owned();
                }
                index += 1;
                continue;
            }
            if word.starts_with('-') {
                return true;
            }
            break;
        }
        words
            .get(index)
            .is_none_or(|program| self.exists(program, Some(&path)))
    }
}

fn executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn environment_assignment(value: &str) -> bool {
    let Some((name, _)) = value.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
        && chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// Desktop Entry argument boundaries, not shell syntax: single quotes are literal.
#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use tempfile::TempDir;

    use super::*;

    struct Fixture {
        root: TempDir,
        env: CatalogEnvironment,
    }

    impl Fixture {
        fn new() -> Self {
            let root = TempDir::new().unwrap();
            let env = HashMap::from([
                ("HOME".into(), root.path().to_string_lossy().into_owned()),
                (
                    "XDG_DATA_HOME".into(),
                    root.path().join("user").to_string_lossy().into_owned(),
                ),
                (
                    "XDG_DATA_DIRS".into(),
                    root.path().join("system").to_string_lossy().into_owned(),
                ),
                (
                    "XDG_CONFIG_DIRS".into(),
                    root.path().join("config").to_string_lossy().into_owned(),
                ),
                ("XDG_CURRENT_DESKTOP".into(), "clarion".into()),
                ("GTK_ICON_THEME".into(), "Fixture".into()),
                (
                    "PATH".into(),
                    root.path().join("bin").to_string_lossy().into_owned(),
                ),
            ]);
            fs::create_dir_all(root.path().join("bin")).unwrap();
            Self { root, env }
        }

        fn executable(&self, name: &str) -> PathBuf {
            let path = self.root.path().join("bin").join(name);
            fs::write(&path, "fixture executable, never invoked").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path
        }

        fn entry(&self, root: &str, id: &str, fields: &str) -> PathBuf {
            let path = self.root.path().join(root).join("applications").join(id);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                &path,
                format!("[Desktop Entry]\nType=Application\nName={id}\n{fields}"),
            )
            .unwrap();
            path
        }

        fn load(&self) -> AppCatalog {
            AppCatalog::load(&self.env).unwrap()
        }
    }

    #[test]
    fn finds_apps_by_window_id_and_exposes_their_icon_name() {
        let fixture = Fixture::new();
        fixture.entry(
            "user",
            "term.desktop",
            "DBusActivatable=true
Icon=utilities-terminal
StartupWMClass=term-window
",
        );
        let catalog = fixture.load();
        let app = catalog.app_for_window("term-window").unwrap();
        assert_eq!(app.id, "term.desktop");
        assert_eq!(
            catalog.icon_name_for_window("term-window"),
            Some("utilities-terminal")
        );
        assert!(catalog.app_for_window("").is_none());
    }

    #[test]
    fn finds_apps_by_the_exec_program_behind_env_and_field_codes() {
        let fixture = Fixture::new();
        fixture.executable("gnome-disks");
        fixture.entry(
            "user",
            "disks.desktop",
            "Exec=gnome-disks %U
",
        );
        let catalog = fixture.load();
        let app = catalog.app_for_exec("gnome-disks").unwrap();
        assert_eq!(app.id, "disks.desktop");
        assert!(catalog.app_for_exec("missing").is_none());
    }

    #[test]
    fn overrides_mask_system_entries_even_when_hidden_invalid_or_oversized() {
        let fixture = Fixture::new();
        fixture.executable("available");
        for id in [
            "hidden.desktop",
            "nodisplay.desktop",
            "missing.desktop",
            "large.desktop",
            "bad.desktop",
        ] {
            fixture.entry("system", id, "Exec=available\n");
        }
        fixture.entry("user", "hidden.desktop", "Hidden=true\n");
        fixture.entry("user", "nodisplay.desktop", "NoDisplay=true\n");
        fixture.entry("user", "missing.desktop", "Exec=removed\n");
        let large = fixture.entry("user", "large.desktop", "Exec=available\n");
        File::options()
            .write(true)
            .open(large)
            .unwrap()
            .set_len(MAX_DESKTOP_BYTES + 1)
            .unwrap();
        let invalid = fixture.entry("user", "bad.desktop", "");
        fs::write(invalid, [0xff, 0xfe]).unwrap();
        fixture.entry("system", "visible.desktop", "Exec=available\n");
        let catalog = fixture.load();
        assert_eq!(
            catalog
                .apps()
                .iter()
                .map(|app| app.id.as_str())
                .collect::<Vec<_>>(),
            ["visible.desktop"]
        );
    }

    #[test]
    fn localizes_metadata_and_matches_all_unicode_search_terms() {
        let mut fixture = Fixture::new();
        fixture.env.insert("LANG".into(), "zh_CN.UTF-8".into());
        fixture.entry("user", "browser.desktop", "DBusActivatable=true\nName=Browser\nName[zh]=浏览器\nName[zh_CN]=空间浏览器\nComment[zh_CN]=读取\\s网页\nGenericName[zh_CN]=互联网\nKeywords[zh_CN]=中文;搜索;WEB;\nOnlyShowIn=clarion;GNOME;\nCategories=Network;WebBrowser;\n[Desktop Action private]\nName=Ignored\n");
        fixture.entry(
            "user",
            "excluded.desktop",
            "DBusActivatable=true\nNotShowIn=clarion;\n",
        );
        fixture.entry(
            "user",
            "other.desktop",
            "DBusActivatable=true\nOnlyShowIn=GNOME;\n",
        );
        let catalog = fixture.load();
        let app = catalog.get("browser.desktop").unwrap();
        assert_eq!(catalog.apps().len(), 1);
        assert_eq!(app.name, "空间浏览器");
        assert_eq!(app.description, "读取 网页");
        assert_eq!(app.category, AppCategory::InformationReading);
        assert_eq!(catalog.search("中文 WEB 互联网").len(), 1);
        assert_eq!(catalog.search("中文 missing").len(), 0);
        assert_eq!(catalog.search(" \t\n").len(), 1);
        assert_eq!(catalog.search("ignored").len(), 0);
    }

    #[test]
    fn desktop_actions_are_parsed_in_declared_order() {
        let mut fixture = Fixture::new();
        fixture.env.insert("LANG".into(), "zh_CN.UTF-8".into());
        fixture.executable("editor");
        fixture.entry(
            "user",
            "editor.desktop",
            "Exec=editor %U\nActions=new;settings;missing;\n[Desktop Action new]\nName=New Window\nName[zh_CN]=新窗口\nExec=editor --new-window\nIcon=window-new\n[Desktop Action settings]\nName=Settings\nExec=editor --settings\n[Desktop Action missing]\nName=No Exec\n",
        );
        let catalog = fixture.load();
        let app = catalog.get("editor.desktop").unwrap();
        assert_eq!(
            app.actions
                .iter()
                .map(|action| action.id.as_str())
                .collect::<Vec<_>>(),
            ["new", "settings"]
        );
        assert_eq!(app.actions[0].name, "新窗口");
        assert_eq!(app.actions[0].exec, "editor --new-window");
        assert_eq!(app.actions[0].icon.as_deref(), Some("window-new"));
        assert_eq!(app.actions[1].name, "Settings");
        assert!(app.actions[1].icon.is_none());
    }

    #[test]
    fn empty_locale_overrides_fall_back_without_losing_localized_search() {
        let mut fixture = Fixture::new();
        fixture.entry(
            "user",
            "browser.desktop",
            "DBusActivatable=true\nName=Browser\nName[zh_CN]=浏览器\nName[en_US]=English Browser\nKeywords[zh_CN]=网页;\n",
        );
        for (all, messages, lang, name, query, matches) in [
            ("", "", "zh_CN.UTF-8", "浏览器", "网页", 1),
            ("", "zh_CN.UTF-8", "en_US.UTF-8", "浏览器", "网页", 1),
            (
                "en_US.UTF-8",
                "zh_CN.UTF-8",
                "zh_CN.UTF-8",
                "English Browser",
                "网页",
                0,
            ),
        ] {
            fixture.env.insert("LC_ALL".into(), all.into());
            fixture.env.insert("LC_MESSAGES".into(), messages.into());
            fixture.env.insert("LANG".into(), lang.into());
            let catalog = fixture.load();
            assert_eq!(
                catalog.get("browser.desktop").unwrap().name,
                name,
                "LC_ALL={all:?}, LC_MESSAGES={messages:?}, LANG={lang:?}"
            );
            assert_eq!(catalog.search(query).len(), matches);
        }
    }

    #[test]
    fn preserves_dbus_activation_but_checks_tryexec_and_executable_bits() {
        let fixture = Fixture::new();
        fixture.executable("available");
        fixture.entry(
            "user",
            "dbus.desktop",
            "DBusActivatable=true\nExec=removed-optional-fallback\n",
        );
        fixture.entry(
            "user",
            "valid.desktop",
            "Exec=available\nTryExec=available\n",
        );
        fixture.entry(
            "user",
            "removed.desktop",
            "DBusActivatable=true\nTryExec=removed\n",
        );
        fixture.entry("user", "empty.desktop", "Exec=\n");
        fs::write(fixture.root.path().join("bin/plain"), "not executable").unwrap();
        fs::create_dir(fixture.root.path().join("bin/folder")).unwrap();
        fixture.entry("user", "plain.desktop", "Exec=plain\n");
        fixture.entry("user", "folder.desktop", "Exec=folder\n");
        let catalog = fixture.load();
        assert_eq!(
            catalog
                .apps()
                .iter()
                .map(|app| app.id.as_str())
                .collect::<Vec<_>>(),
            ["dbus.desktop", "valid.desktop"]
        );
    }

    #[test]
    fn checks_quoted_programs_and_env_path_without_evaluating_payloads() {
        let fixture = Fixture::new();
        fixture.executable("env");
        let quoted = fixture.executable("a program");
        let wine = fixture.executable("wine");
        fixture.entry(
            "user",
            "quoted.desktop",
            &format!("Exec=\"{}\" $(touch ignored) %U\n", quoted.display()),
        );
        fixture.entry(
            "user",
            "wine.desktop",
            "Exec=env WINEPREFIX=/preserved wine \"C:\\App.exe\" %f\n",
        );
        fixture.entry(
            "user",
            "env-path.desktop",
            &format!(
                "Exec=env \"PATH={}\" -- wine %f\n",
                wine.parent().unwrap().display()
            ),
        );
        fixture.entry(
            "user",
            "missing.desktop",
            "Exec=env WINEPREFIX=/preserved removed %f\n",
        );
        fixture.entry(
            "user",
            "options.desktop",
            "Exec=env -S \"unknown grammar\"\n",
        );
        fixture.entry(
            "user",
            "relative.desktop",
            "Exec=./application --directory-dependent\n",
        );
        let catalog = fixture.load();
        assert_eq!(catalog.apps().len(), 5);
        assert!(catalog.get("missing.desktop").is_none());
        assert!(!fixture.root.path().join("ignored").exists());
    }

    #[test]
    fn handles_nested_ids_and_symlink_files_without_following_directory_links() {
        let fixture = Fixture::new();
        let source = fixture.entry("user", "nested/app.desktop", "DBusActivatable=true\n");
        let exported = fixture
            .root
            .path()
            .join("user/applications/exported.desktop");
        symlink(&source, &exported).unwrap();
        let outside = fixture.root.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            outside.join("unexpected.desktop"),
            "[Desktop Entry]\nType=Application\nName=Unexpected\nDBusActivatable=true\n",
        )
        .unwrap();
        symlink(
            outside,
            fixture.root.path().join("user/applications/directory"),
        )
        .unwrap();
        let catalog = fixture.load();
        assert_eq!(catalog.apps().len(), 2);
        assert!(catalog.get("nested-app.desktop").is_some());
        assert!(catalog.get("exported.desktop").is_some());
        fs::remove_file(source).unwrap();
        assert!(fixture.load().apps().is_empty());
    }

    #[test]
    fn xdg_roots_are_absolute_ordered_deduplicated_and_relative_path_is_uncertain() {
        let mut fixture = Fixture::new();
        let system = fixture
            .root
            .path()
            .join("system")
            .to_string_lossy()
            .into_owned();
        fixture
            .env
            .insert("XDG_DATA_HOME".into(), "relative".into());
        fixture.env.insert(
            "XDG_DATA_DIRS".into(),
            format!("{system}:relative:{system}"),
        );
        assert_eq!(
            data_roots(&fixture.env),
            [
                fixture.root.path().join(".local/share"),
                PathBuf::from(system)
            ]
        );
        fixture.env.insert(
            "XDG_DATA_HOME".into(),
            fixture
                .root
                .path()
                .join("user")
                .to_string_lossy()
                .into_owned(),
        );
        fixture.entry("user", "uncertain.desktop", "Exec=working-directory-tool\n");
        assert!(fixture.load().apps().is_empty());
        fixture.env.insert(
            "PATH".into(),
            format!("{}:", fixture.root.path().join("bin").display()),
        );
        assert_eq!(fixture.load().apps().len(), 1);
    }

    #[test]
    fn recent_suggestions_preserve_order_skip_missing_and_deduplicate() {
        let fixture = Fixture::new();
        fixture.entry("user", "alpha.desktop", "DBusActivatable=true\n");
        fixture.entry("user", "beta.desktop", "DBusActivatable=true\n");
        let catalog = fixture.load();
        let recent =
            ["missing", " beta.desktop ", "beta.desktop", "alpha.desktop"].map(str::to_owned);
        assert_eq!(
            catalog
                .suggested(&recent, 5)
                .iter()
                .map(|app| app.id.as_str())
                .collect::<Vec<_>>(),
            ["beta.desktop", "alpha.desktop"]
        );
        assert_eq!(catalog.suggested(&recent, 1).len(), 1);
        assert!(catalog.suggested(&recent, 0).is_empty());
    }

    #[test]
    fn maps_specific_xdg_categories_to_one_fixed_tahoe_group() {
        for (raw, expected) in [
            ("Network;WebBrowser;", AppCategory::InformationReading),
            ("AudioVideo;Player;", AppCategory::Entertainment),
            ("AudioVideo;AudioVideoEditing;", AppCategory::Creativity),
            ("Network;InstantMessaging;", AppCategory::Social),
            ("Office;Finance;", AppCategory::ProductivityFinance),
            ("System;Utility;", AppCategory::Utilities),
            ("Unrecognized;", AppCategory::Other),
        ] {
            assert_eq!(AppCategory::from_xdg(&string_list(raw)), expected);
        }
        assert_eq!(AppCategory::ALL.len(), 7);
        assert_eq!(AppCategory::ProductivityFinance.title(), "生产力与财务");
    }

    #[test]
    fn desktop_entries_parse_deduplicate_and_normalize_mime_types() {
        let fixture = Fixture::new();
        fixture.entry(
            "user",
            "viewer.desktop",
            "DBusActivatable=true\nMimeType=text/plain; image/png;TEXT/PLAIN;;\n",
        );
        fixture.entry("user", "plain.desktop", "DBusActivatable=true\n");
        let catalog = fixture.load();
        let viewer = catalog.get("viewer.desktop").unwrap();
        assert_eq!(viewer.mime_types, ["text/plain", "image/png"]);
        assert!(catalog.get("plain.desktop").unwrap().mime_types.is_empty());
    }

    #[test]
    fn locale_modifier_and_language_fallback_preserve_desktop_entry_escapes() {
        let mut env = CatalogEnvironment::new();
        env.insert("LC_ALL".into(), "sr_RS.UTF-8@latin".into());
        env.insert("LANG".into(), "zh_CN.UTF-8".into());
        assert_eq!(
            locale_candidates(&env),
            ["sr_RS@latin", "sr_RS", "sr@latin", "sr"]
        );
        let entry = DesktopEntry::parse("[Desktop Entry]\nName=Base\nName[sr]=Language\nName[sr@latin]=Latin\nComment=Space\\sand\\nnewline\\q");
        let base = entry.base().unwrap();
        assert_eq!(
            base.localized("Name", &locale_candidates(&env)),
            Some("Latin")
        );
        assert_eq!(base.get("Comment"), Some("Space and\nnewline\\q"));
    }
}
