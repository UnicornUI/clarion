// SPDX-License-Identifier: GPL-3.0-or-later
//! Filesystem icon-theme resolution with explicit desktop policies.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use clarion_xdg::cache::CacheDir;
use clarion_xdg::{read_text_bounded, Environment, PlatformDirs};
use icon_cache::file::OwnedIconCache;
use icon_cache::IconCache;
use walkdir::WalkDir;

use crate::settings::configured_icon_theme;

const MAX_THEME_BYTES: u64 = 256 * 1024;
const MAX_INHERITED_THEMES: usize = 32;

type Ini = HashMap<String, HashMap<String, String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconPolicy {
    /// Follow `index.theme`, hicolor and pixmaps. This is the launcher's
    /// specification-oriented path.
    Spec,
    /// Follow the selected theme first, then scan every installed theme and
    /// prefer bitmaps for non-symbolic names. This preserves the Shell look.
    Desktop,
}

#[derive(Debug)]
pub struct IconResolver {
    theme: String,
    roots: Vec<PathBuf>,
    pixmaps: Vec<PathBuf>,
    themes: HashMap<String, Arc<ThemeSource>>,
    cache: HashMap<(String, u32), Option<PathBuf>>,
    policy: IconPolicy,
}

impl IconResolver {
    pub fn new(environment: &Environment) -> Self {
        Self::with_policy(environment, IconPolicy::Spec)
    }

    pub fn with_policy(environment: &Environment, policy: IconPolicy) -> Self {
        let fallback = match policy {
            IconPolicy::Spec => "Adwaita",
            IconPolicy::Desktop => "hicolor",
        };
        let theme = configured_icon_theme(environment).unwrap_or_else(|| fallback.to_owned());
        Self::with_theme(environment, &theme, policy)
    }

    pub fn with_theme(environment: &Environment, theme: &str, policy: IconPolicy) -> Self {
        let dirs = PlatformDirs::from_env(environment);
        let mut roots = Vec::new();
        if let Some(home) = dirs.home() {
            roots.push(home.join(".icons"));
        }
        roots.extend(dirs.data_roots("icons"));
        deduplicate(&mut roots);
        let mut pixmaps = dirs.data_roots("pixmaps");
        pixmaps.push(PathBuf::from("/usr/share/pixmaps"));
        deduplicate(&mut pixmaps);
        Self {
            theme: theme.to_owned(),
            roots,
            pixmaps,
            themes: HashMap::new(),
            cache: HashMap::new(),
            policy,
        }
    }

    /// Retained for callers that still pass a cache policy. Icon lookups now
    /// use the GTK `icon-theme.cache` files directly and never write a Clarion
    /// index.
    pub fn with_cache(self, _cache: Option<CacheDir>) -> Self {
        self
    }

    /// Kept for API compatibility; resolution is read-only in every mode now.
    pub fn read_only(self) -> Self {
        self
    }

    pub fn theme(&self) -> &str {
        &self.theme
    }

    pub fn generation(&self) -> u64 {
        0
    }

    pub fn resolve(&mut self, name: &str, pixel_size: u32) -> Option<PathBuf> {
        let pixel_size = pixel_size.clamp(1, 512);
        let key = (name.to_owned(), pixel_size);
        if let Some(path) = self.cache.get(&key) {
            return path.clone();
        }
        let path = if Path::new(name).is_absolute() {
            supported_file(Path::new(name)).then(|| PathBuf::from(name))
        } else if single_component(name) {
            match self.policy {
                IconPolicy::Spec => {
                    let mut visited = HashSet::new();
                    let theme = self.theme.clone();
                    self.resolve_theme(&theme, name, pixel_size, &mut visited)
                        .or_else(|| self.resolve_theme("hicolor", name, pixel_size, &mut visited))
                        .or_else(|| {
                            self.roots
                                .iter()
                                .chain(&self.pixmaps)
                                .find_map(|root| unthemed_icon(root, name, pixel_size))
                        })
                }
                IconPolicy::Desktop => self.resolve_desktop(name, pixel_size),
            }
        } else {
            None
        };
        if self.cache.len() >= 4096 {
            self.cache.clear();
        }
        self.cache.insert(key, path.clone());
        path
    }

    fn load_theme(&mut self, theme: &str) -> Arc<ThemeSource> {
        Arc::new(ThemeSource::load(&self.roots, theme))
    }

    fn resolve_desktop(&mut self, name: &str, pixel_size: u32) -> Option<PathBuf> {
        let selected = self.theme.clone();
        let mut visited = HashSet::new();
        if let Some(path) = self.resolve_theme(&selected, name, pixel_size, &mut visited) {
            return Some(path);
        }
        if selected != "hicolor" {
            if let Some(path) = self.resolve_theme("hicolor", name, pixel_size, &mut visited) {
                return Some(path);
            }
        }
        self.desktop_fallback(name).or_else(|| {
            self.pixmaps
                .iter()
                .find_map(|root| unthemed_icon(root, name, pixel_size))
        })
    }

    fn resolve_theme(
        &mut self,
        theme: &str,
        name: &str,
        pixel_size: u32,
        visited: &mut HashSet<String>,
    ) -> Option<PathBuf> {
        if !single_component(theme)
            || visited.len() >= MAX_INHERITED_THEMES
            || !visited.insert(theme.to_owned())
        {
            return None;
        }
        if !self.themes.contains_key(theme) {
            let index = self.load_theme(theme);
            self.themes.insert(theme.to_owned(), index);
        }
        let index = Arc::clone(self.themes.get(theme).unwrap());
        if let Some(path) = index.find(name, pixel_size) {
            return Some(path);
        }
        let inherited = index.inherits.clone();
        for parent in inherited {
            if let Some(path) = self.resolve_theme(&parent, name, pixel_size, visited) {
                return Some(path);
            }
        }
        None
    }

    fn desktop_fallback(&self, name: &str) -> Option<PathBuf> {
        let system = PathBuf::from("/usr/share/icons");
        let mut scan = Vec::new();
        if self.roots.iter().any(|root| *root == system) {
            scan.push(system.clone());
        }
        scan.extend(self.roots.iter().filter(|root| **root != system).cloned());
        let mut others = Vec::new();
        for root in scan {
            let Ok(entries) = fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let theme = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned());
                if path.is_dir()
                    && theme
                        .as_deref()
                        .is_none_or(|theme| theme != self.theme && theme != "hicolor")
                {
                    others.push(path);
                }
            }
        }
        others.sort();
        for theme in others {
            if let Some(path) = probe_theme(&theme, name) {
                return Some(path);
            }
        }
        self.pixmaps
            .iter()
            .find_map(|root| unthemed_icon(root, name, 256))
    }
}

#[derive(Debug)]
struct ThemeSource {
    caches: Vec<CacheSource>,
    fallback: OnceCell<Arc<ThemeIndex>>,
    roots: Vec<PathBuf>,
    theme: String,
    inherits: Vec<String>,
}

#[derive(Debug)]
struct CacheSource {
    theme_dir: PathBuf,
    cache: OwnedIconCache,
}

impl ThemeSource {
    fn load(roots: &[PathBuf], theme: &str) -> Self {
        let inherits = theme_inherits(roots, theme);
        let mut caches = Vec::new();
        for root in roots {
            let theme_dir = root.join(theme);
            if !theme_dir.is_dir() {
                continue;
            }
            if let Some(cache) = open_icon_cache(&theme_dir) {
                caches.push(CacheSource { theme_dir, cache });
            }
        }
        Self {
            caches,
            fallback: OnceCell::new(),
            roots: roots.to_vec(),
            theme: theme.to_owned(),
            inherits,
        }
    }

    fn find(&self, name: &str, pixel_size: u32) -> Option<PathBuf> {
        for source in &self.caches {
            if let Ok(cache) = source.cache.icon_cache() {
                if let Some(path) = find_in_icon_cache(&cache, &source.theme_dir, name, pixel_size)
                {
                    return Some(path);
                }
            }
        }
        self.fallback
            .get_or_init(|| Arc::new(ThemeIndex::load(&self.roots, &self.theme)))
            .find(name, pixel_size)
    }
}

fn open_icon_cache(theme_dir: &Path) -> Option<OwnedIconCache> {
    let cache_path = theme_dir.join("icon-theme.cache");
    let cache_metadata = fs::metadata(&cache_path).ok()?;
    if !cache_metadata.is_file() {
        return None;
    }
    let index_metadata = fs::metadata(theme_dir.join("index.theme")).ok()?;
    if cache_metadata.modified().ok()? < index_metadata.modified().ok()? {
        return None;
    }
    let cache = OwnedIconCache::open_non_blocking(&cache_path).ok()?;
    cache.icon_cache().ok()?;
    Some(cache)
}

fn theme_inherits(roots: &[PathBuf], theme: &str) -> Vec<String> {
    roots
        .iter()
        .map(|root| root.join(theme).join("index.theme"))
        .find(|path| path.is_file())
        .and_then(|path| read_small(&path))
        .map(|source| parse_ini(&source))
        .and_then(|metadata| {
            metadata
                .get("Icon Theme")
                .and_then(|values| values.get("Inherits"))
                .map(|value| comma_list(value).map(str::to_owned).collect())
        })
        .unwrap_or_default()
}

fn find_in_icon_cache(
    cache: &IconCache<'_>,
    theme_dir: &Path,
    name: &str,
    pixel_size: u32,
) -> Option<PathBuf> {
    let path = Path::new(name);
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| {
            value.eq_ignore_ascii_case("png")
                || value.eq_ignore_ascii_case("svg")
                || value.eq_ignore_ascii_case("xpm")
        });
    let stem = extension
        .map(|_| path.file_stem().and_then(|value| value.to_str()))
        .flatten()
        .unwrap_or(name);
    let icon = cache.icon(stem)?;
    let mut best: Option<((bool, u32, bool, usize, u32), PathBuf)> = None;
    for image in icon.image_list.iter() {
        let size = DirectorySize::from_cache_directory(image.directory);
        for suffix in cache_suffixes(image.icon_flags) {
            let suffix = match extension {
                Some(extension) => format!(".{extension}"),
                None => suffix.to_owned(),
            };
            let candidate = theme_dir
                .join(image.directory)
                .join(format!("{stem}{suffix}"));
            if !supported_file(&candidate) {
                continue;
            }
            let candidate_meta = Candidate {
                path: 0,
                size,
                priority: 0,
            };
            let Some(rank) = candidate_meta.rank(&candidate, pixel_size) else {
                continue;
            };
            if best.as_ref().is_none_or(|(old, _)| rank < *old) {
                best = Some((rank, candidate));
            }
        }
    }
    best.map(|(_, path)| path)
}

fn cache_suffixes(flags: icon_cache::raw::Flags) -> Vec<&'static str> {
    let mut suffixes = Vec::new();
    if flags.has_suffix_svg() {
        suffixes.push(".svg");
    }
    if flags.has_suffix_png() {
        suffixes.push(".png");
    }
    if flags.has_suffix_xpm() {
        suffixes.push(".xpm");
    }
    if flags.bits() & icon_cache::raw::Flags::HAS_ICON_FILE != 0 {
        suffixes.push("");
    }
    if suffixes.is_empty() {
        suffixes.extend([".svg", ".png"]);
    }
    suffixes
}

#[derive(Clone, Debug, Default)]
struct ThemeIndex {
    files: HashMap<String, Vec<Candidate>>,
    paths: String,
    path_ends: Vec<u32>,
    path_ids: HashMap<PathBuf, u32>,
}

impl ThemeIndex {
    fn load(roots: &[PathBuf], theme: &str) -> Self {
        let metadata_path = roots
            .iter()
            .map(|root| root.join(theme).join("index.theme"))
            .find(|path| path.is_file());
        let metadata = metadata_path
            .and_then(|path| read_small(&path))
            .map(|source| parse_ini(&source))
            .unwrap_or_default();
        let theme_info = metadata.get("Icon Theme");
        let directories = ["Directories", "ScaledDirectories"]
            .iter()
            .filter_map(|key| theme_info.and_then(|values| values.get(*key)))
            .flat_map(|value| comma_list(value))
            .filter(|directory| safe_relative_path(directory))
            .map(|directory| {
                (
                    directory.to_owned(),
                    DirectorySize::from_metadata(metadata.get(directory)),
                )
            })
            .collect::<Vec<_>>();
        let mut index = Self {
            files: HashMap::new(),
            paths: String::new(),
            path_ends: Vec::new(),
            path_ids: HashMap::new(),
        };
        for (priority, root) in roots.iter().enumerate() {
            let root = root.join(theme);
            if directories.is_empty() {
                for entry in WalkDir::new(&root)
                    .follow_links(false)
                    .max_depth(5)
                    .into_iter()
                    .filter_map(Result::ok)
                {
                    if !entry.file_type().is_dir() {
                        let size = DirectorySize::from_path(entry.path());
                        index.insert(entry.into_path(), size, priority);
                    }
                }
            } else {
                index.scan_directory(&root, DirectorySize::default(), priority);
                for (directory, size) in &directories {
                    index.scan_directory(&root.join(directory), *size, priority);
                }
            }
        }
        index.path_ids.clear();
        index
    }

    fn scan_directory(&mut self, directory: &Path, size: DirectorySize, priority: usize) {
        let Ok(entries) = fs::read_dir(directory) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            if entry.file_type().is_ok_and(|kind| !kind.is_dir()) {
                self.insert(entry.path(), size, priority);
            }
        }
    }

    fn insert(&mut self, path: PathBuf, size: DirectorySize, priority: usize) {
        if !supported_extension(&path) {
            return;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return;
        };
        let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
            return;
        };
        let Some(path_id) = self.path_id(&path) else {
            return;
        };
        let candidate = Candidate {
            path: path_id,
            size,
            priority: priority as u32,
        };
        self.files
            .entry(name.to_owned())
            .or_default()
            .push(candidate.clone());
        self.files
            .entry(stem.to_owned())
            .or_default()
            .push(candidate);
    }

    fn path_id(&mut self, path: &Path) -> Option<u32> {
        if let Some(id) = self.path_ids.get(path) {
            return Some(*id);
        }
        let text = path.to_str()?;
        let id = self.path_ends.len() as u32;
        self.paths.push_str(text);
        self.path_ends.push(self.paths.len() as u32);
        self.path_ids.insert(path.to_path_buf(), id);
        Some(id)
    }

    fn path_at(&self, id: u32) -> Option<&str> {
        let end = *self.path_ends.get(id as usize)? as usize;
        let start = if id == 0 {
            0
        } else {
            *self.path_ends.get(id as usize - 1)? as usize
        };
        self.paths.get(start..end)
    }

    fn find(&self, name: &str, pixel_size: u32) -> Option<PathBuf> {
        self.files
            .get(name)?
            .iter()
            .filter_map(|candidate| {
                let path = self.path_at(candidate.path)?;
                let rank = candidate.rank(Path::new(path), pixel_size)?;
                Some((rank, path))
            })
            .min()
            .map(|(_, path)| PathBuf::from(path))
    }
}

#[derive(Debug, Clone, Copy)]
enum DirectoryKind {
    Fixed,
    Scalable { min: u32, max: u32 },
    Threshold(u32),
}

#[derive(Debug, Clone, Copy)]
struct DirectorySize {
    size: u32,
    scale: u32,
    kind: DirectoryKind,
}

impl Default for DirectorySize {
    fn default() -> Self {
        Self {
            size: 48,
            scale: 1,
            kind: DirectoryKind::Fixed,
        }
    }
}

impl DirectorySize {
    fn from_metadata(values: Option<&HashMap<String, String>>) -> Self {
        let Some(values) = values else {
            return Self::default();
        };
        let number = |key: &str, default| {
            values
                .get(key)
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(default)
        };
        let size = number("Size", 48).max(1);
        let kind = match values.get("Type").map(String::as_str) {
            Some("Fixed") => DirectoryKind::Fixed,
            Some("Scalable") => DirectoryKind::Scalable {
                min: number("MinSize", size),
                max: number("MaxSize", size),
            },
            _ => DirectoryKind::Threshold(number("Threshold", 2)),
        };
        Self {
            size,
            scale: number("Scale", 1).clamp(1, 16),
            kind,
        }
    }

    fn from_cache_directory(directory: &Path) -> Self {
        let mut size = None;
        let mut scale = 1;
        let mut kind = None;
        for component in directory.components() {
            let Some(value) = component.as_os_str().to_str() else {
                continue;
            };
            let (name, factor) = match value.split_once('@') {
                Some((name, factor)) => (name, factor.strip_suffix('x')),
                None => (value, None),
            };
            if let Some(factor) = factor.and_then(|factor| factor.parse::<u32>().ok()) {
                scale = factor.clamp(1, 16);
            }
            if name == "scalable" || name == "symbolic" {
                kind = Some(DirectoryKind::Scalable { min: 1, max: 512 });
            } else if let Some((width, height)) = name.split_once('x') {
                if let (Ok(width), Ok(height)) = (width.parse::<u32>(), height.parse::<u32>()) {
                    size = Some(width.max(height).max(1));
                }
            } else if let Ok(value) = name.parse::<u32>() {
                size = Some(value.max(1));
            }
        }
        Self {
            size: size.unwrap_or(48),
            scale,
            kind: kind.unwrap_or(DirectoryKind::Fixed),
        }
    }

    fn from_path(path: &Path) -> Self {
        for component in path.components().rev() {
            let Some(value) = component.as_os_str().to_str() else {
                continue;
            };
            if value == "scalable" || value == "symbolic" {
                return Self {
                    kind: DirectoryKind::Scalable { min: 1, max: 512 },
                    ..Self::default()
                };
            }
            if let Some((width, height)) = value.split_once('x') {
                if let (Ok(width), Ok(height)) = (width.parse::<u32>(), height.parse::<u32>()) {
                    return Self {
                        size: width.max(height).max(1),
                        ..Self::default()
                    };
                }
            }
        }
        Self::default()
    }

    fn distance(self, pixels: u32) -> u32 {
        let (min, max) = match self.kind {
            DirectoryKind::Fixed => (self.size, self.size),
            DirectoryKind::Scalable { min, max } => (min.min(max), min.max(max)),
            DirectoryKind::Threshold(threshold) => (
                self.size.saturating_sub(threshold),
                self.size.saturating_add(threshold),
            ),
        };
        let min = min.saturating_mul(self.scale);
        let max = max.saturating_mul(self.scale);
        if pixels < min {
            min - pixels
        } else {
            pixels.saturating_sub(max)
        }
    }
}

#[derive(Debug, Clone)]
struct Candidate {
    path: u32,
    size: DirectorySize,
    priority: u32,
}

impl Candidate {
    fn rank(&self, path: &Path, pixels: u32) -> Option<(bool, u32, bool, usize, u32)> {
        if !supported_file(path) {
            return None;
        }
        let svg = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
        let undersized = !svg && png_extent(path).is_none_or(|extent| extent < pixels);
        Some((
            undersized,
            self.size.distance(pixels),
            svg,
            self.priority as usize,
            self.size.scale,
        ))
    }
}

fn probe_theme(dir: &Path, name: &str) -> Option<PathBuf> {
    const SIZES: &[&str] = &[
        "scalable", "symbolic", "256", "256x256", "128", "128x128", "96", "96x96", "64", "64x64",
        "48", "48x48", "32", "32x32", "24", "24x24", "22", "22x22", "16", "16x16",
    ];
    const CATEGORIES: &[&str] = &[
        "devices",
        "status",
        "actions",
        "apps",
        "panel",
        "places",
        "mimes",
        "categories",
        "",
    ];
    for size in SIZES {
        for category in CATEGORIES {
            let extensions: &[&str] = if name.ends_with("symbolic") {
                &["svg", "png"]
            } else {
                &["png", "svg"]
            };
            for extension in extensions {
                let path = dir
                    .join(size)
                    .join(category)
                    .join(format!("{name}.{extension}"));
                if path.is_file() {
                    return Some(path);
                }
                let path = dir
                    .join(category)
                    .join(size)
                    .join(format!("{name}.{extension}"));
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn unthemed_icon(root: &Path, name: &str, pixel_size: u32) -> Option<PathBuf> {
    let paths = if supported_extension(Path::new(name)) {
        vec![root.join(name)]
    } else {
        vec![
            root.join(format!("{name}.png")),
            root.join(format!("{name}.svg")),
        ]
    };
    paths
        .into_iter()
        .filter_map(|path| {
            let candidate = Candidate {
                path: 0,
                size: DirectorySize::default(),
                priority: 0,
            };
            let rank = candidate.rank(&path, pixel_size)?;
            Some((rank, path))
        })
        .min()
        .map(|(_, path)| path)
}

fn supported_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("png") || extension.eq_ignore_ascii_case("svg")
        })
}

fn supported_file(path: &Path) -> bool {
    supported_extension(path) && fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn png_extent(path: &Path) -> Option<u32> {
    let mut header = [0; 24];
    fs::File::open(path).ok()?.read_exact(&mut header).ok()?;
    if &header[..8] != b"\x89PNG\r\n\x1a\n" || &header[12..16] != b"IHDR" {
        return None;
    }
    Some(
        u32::from_be_bytes(header[16..20].try_into().ok()?)
            .max(u32::from_be_bytes(header[20..24].try_into().ok()?)),
    )
}

fn read_small(path: &Path) -> Option<String> {
    read_text_bounded(path, MAX_THEME_BYTES).ok()
}

fn single_component(value: &str) -> bool {
    let mut components = Path::new(value).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn safe_relative_path(value: &str) -> bool {
    !value.is_empty()
        && Path::new(value)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn deduplicate(paths: &mut Vec<PathBuf>) {
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
}

fn comma_list(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn parse_ini(source: &str) -> Ini {
    let mut sections = Ini::new();
    let mut section = String::new();
    for line in source.lines().map(str::trim) {
        if line.starts_with('#') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            section = name.to_owned();
        } else if let Some((key, value)) = line.split_once('=') {
            sections
                .entry(section.clone())
                .or_default()
                .insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    sections
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use tempfile::TempDir;

    use super::*;

    fn environment(root: &TempDir) -> Environment {
        HashMap::from([
            ("HOME".into(), root.path().to_string_lossy().into_owned()),
            (
                "XDG_DATA_HOME".into(),
                root.path().join("data").to_string_lossy().into_owned(),
            ),
            (
                "XDG_DATA_DIRS".into(),
                root.path().join("system").to_string_lossy().into_owned(),
            ),
            (
                "XDG_CONFIG_DIRS".into(),
                root.path().join("config").to_string_lossy().into_owned(),
            ),
            ("GTK_ICON_THEME".into(), "Fixture".into()),
        ])
    }

    fn write(path: &Path, source: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }

    fn png(path: &Path, size: u32) {
        let mut header = *b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\0\0\0\0\0";
        header[16..20].copy_from_slice(&size.to_be_bytes());
        header[20..24].copy_from_slice(&size.to_be_bytes());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, header).unwrap();
    }

    #[test]
    fn prefers_adequate_artwork_in_selected_theme_before_inheritance() {
        let root = TempDir::new().unwrap();
        let theme = root.path().join("data/icons/Fixture");
        write(&theme.join("index.theme"), "[Icon Theme]\nDirectories=32x32/apps,256x256/apps\nInherits=Parent\n[32x32/apps]\nSize=32\nType=Fixed\n[256x256/apps]\nSize=256\nType=Fixed\n");
        let low = theme.join("32x32/apps/demo.png");
        let high = theme.join("256x256/apps/demo.png");
        png(&low, 32);
        png(&high, 256);
        let parent = root.path().join("data/icons/Parent/scalable/apps/demo.svg");
        write(&parent, "<svg/>");
        let mut resolver = IconResolver::new(&environment(&root));
        assert_eq!(resolver.resolve("demo", 128), Some(high));
        assert_eq!(resolver.resolve("demo", 24), Some(low));
        assert_eq!(
            resolver.resolve("demo", 512).unwrap().parent(),
            Some(theme.join("256x256/apps").as_path())
        );
    }

    #[test]
    fn reads_gtk_settings_and_follows_inheritance_cycles_then_hicolor() {
        let root = TempDir::new().unwrap();
        let mut env = environment(&root);
        env.remove("GTK_ICON_THEME");
        write(
            &root.path().join(".config/gtk-3.0/settings.ini"),
            "[Settings]\ngtk-icon-theme-name=Custom\n",
        );
        write(
            &root.path().join("data/icons/Custom/index.theme"),
            "[Icon Theme]\nInherits=Parent\n",
        );
        write(
            &root.path().join("data/icons/Parent/index.theme"),
            "[Icon Theme]\nInherits=Custom\n",
        );
        let inherited = root
            .path()
            .join("data/icons/Parent/scalable/apps/inherited.svg");
        write(&inherited, "<svg/>");
        let fallback = root
            .path()
            .join("system/icons/hicolor/scalable/apps/fallback.svg");
        write(&fallback, "<svg/>");
        let mut resolver = IconResolver::new(&env);
        assert_eq!(resolver.resolve("inherited", 128), Some(inherited));
        assert_eq!(resolver.resolve("fallback", 128), Some(fallback));
    }

    #[test]
    fn honors_physical_sizes_and_preserves_user_theme_priority() {
        let root = TempDir::new().unwrap();
        let theme = root.path().join("data/icons/Fixture");
        write(&theme.join("index.theme"), "[Icon Theme]\nDirectories=64x64@2/apps,128x128/apps\n[64x64@2/apps]\nSize=64\nScale=2\nType=Fixed\n[128x128/apps]\nSize=128\nType=Fixed\n");
        let user = theme.join("64x64@2/apps/demo.png");
        png(&user, 128);
        png(
            &root
                .path()
                .join("system/icons/Fixture/64x64@2/apps/demo.png"),
            128,
        );
        let mut resolver = IconResolver::new(&environment(&root));
        assert_eq!(resolver.resolve("demo", 128), Some(user));
    }

    #[test]
    fn resolves_absolute_and_exported_symlink_files_and_pixmaps() {
        let root = TempDir::new().unwrap();
        let original = root.path().join("original.svg");
        write(&original, "<svg/>");
        let exported = root
            .path()
            .join("data/icons/hicolor/scalable/apps/exported.svg");
        fs::create_dir_all(exported.parent().unwrap()).unwrap();
        symlink(&original, &exported).unwrap();
        let fallback = root.path().join("system/pixmaps/other.png");
        png(&fallback, 128);
        let mut resolver = IconResolver::new(&environment(&root));
        assert_eq!(
            resolver.resolve(original.to_str().unwrap(), 128),
            Some(original)
        );
        assert_eq!(resolver.resolve("exported", 128), Some(exported));
        assert_eq!(resolver.resolve("other", 128), Some(fallback));
        assert_eq!(resolver.resolve("../original", 128), None);
        assert_eq!(resolver.resolve("not-present", 128), None);
    }

    #[test]
    fn desktop_policy_scans_other_themes_while_spec_does_not() {
        let root = TempDir::new().unwrap();
        let env = environment(&root);
        write(
            &root.path().join("data/icons/Fixture/index.theme"),
            "[Icon Theme]\n",
        );
        let other = root.path().join("data/icons/Other/256x256/apps/only.png");
        png(&other, 256);
        let mut spec = IconResolver::with_policy(&env, IconPolicy::Spec);
        assert_eq!(spec.resolve("only", 64), None);
        let mut desktop = IconResolver::with_policy(&env, IconPolicy::Desktop);
        assert_eq!(desktop.resolve("only", 64), Some(other));
    }
    #[test]
    fn cache_directory_names_carry_size_scale_and_kind() {
        let scalable = DirectorySize::from_cache_directory(Path::new("apps@2x/scalable"));
        assert_eq!(scalable.size, 48);
        assert_eq!(scalable.scale, 2);
        assert!(matches!(scalable.kind, DirectoryKind::Scalable { .. }));

        let fixed = DirectorySize::from_cache_directory(Path::new("apps/24@3x"));
        assert_eq!(fixed.size, 24);
        assert_eq!(fixed.scale, 3);
        assert!(matches!(fixed.kind, DirectoryKind::Fixed));

        let pixels = DirectorySize::from_cache_directory(Path::new("16x16@2x/places"));
        assert_eq!(pixels.size, 16);
        assert_eq!(pixels.scale, 2);
    }
}
