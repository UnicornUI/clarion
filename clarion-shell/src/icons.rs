// SPDX-License-Identifier: GPL-3.0-or-later
//! Icon theme lookup and artwork resolution for the whole shell.
//!
//! The desktop picks one icon theme (GTK settings first, then KDE, then
//! `hicolor`). This module is the only place that knows where themes live:
//! callers ask for a freedesktop name and receive
//!
//! * `resolve` — the file the theme ships for that name,
//! * `artwork` / `image` / `trash` — the same file as cached PNG bytes or a
//!   decoded GPUI image, rasterizing SVG first, and
//! * `asset` / `asset_svg` / `symbolic` — the bundled fallback files and the
//!   theme aliases they borrow.
//!
//! Full-colour theme art is SVG, while GPUI's `svg` element paints one flat
//! colour, so non-symbolic names travel through the raster cache. Symbolic
//! names stay vectors and recolour in the renderer. The light/dark variant is
//! switched once (`set_dark`), so resolvers never reason about the shell's
//! appearance themselves; every cache keys on the active theme and therefore
//! invalidates naturally when the desktop's theme changes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::{Image, ImageFormat};

use crate::image_cache::ByteCache;

/// The pixel size artwork is rasterized at. Comfortably above the largest
/// place the shell draws an icon (the desktop grid), so the GPU only ever
/// scales down.
pub(crate) const RASTER: f32 = 256.;
const CACHE_ENTRIES: usize = 512;
const ARTWORK_CACHE_BYTES: usize = 32 * 1024 * 1024;
const IMAGE_CACHE_BYTES: usize = 16 * 1024 * 1024;
const DOCK_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// How long a miss is trusted. Files apps may install the theme while the
/// shell is running, so a miss must not stick for the whole session.
const RETRY_AFTER: Duration = Duration::from_secs(30);

// --------------------------------------------------------------- theme ----

/// The icon theme the desktop currently selected: the GTK settings (both
/// majors) first, then KDE's kdeglobals, then the spec fallback theme.
fn configured() -> String {
    let environment: HashMap<String, String> = std::env::vars().collect();
    clarion_theme::configured_icon_theme(&environment).unwrap_or_else(|| "hicolor".to_owned())
}

/// The icon theme every resolution uses right now. The shell switches the
/// light/dark *variant* here once, when its appearance changes, so callers
/// never have to reason about the appearance themselves.
static ACTIVE_THEME: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// The theme name every lookup keys its cache on.
pub(crate) fn theme() -> String {
    ACTIVE_THEME
        .read()
        .ok()
        .and_then(|theme| theme.clone())
        .unwrap_or_else(configured)
}

/// Point icon resolution at the light or dark variant of the desktop's icon
/// theme. Called when the shell appearance changes and once at startup.
pub(crate) fn set_dark(dark: bool) {
    let environment: HashMap<String, String> = std::env::vars().collect();
    let base = configured();
    let theme = clarion_theme::variant(&base, dark, |name| {
        clarion_theme::icon_theme_exists(&environment, name)
    });
    if let Ok(mut active) = ACTIVE_THEME.write() {
        if active.as_deref() != Some(theme.as_str()) {
            *active = Some(theme);
        }
    }
}

/// Testable variant helper; the real switch uses the same crate function.
#[cfg(test)]
fn variant(base: &str, dark: bool, exists: impl Fn(&str) -> bool) -> String {
    clarion_theme::variant(base, dark, exists)
}

// ---------------------------------------------------------- resolution ----

/// The current theme's artwork for an application's `Icon=` name.
pub(crate) fn app_icon(app: &clarion_app_catalog::DesktopApp) -> Option<PathBuf> {
    app.icon_name.as_deref().and_then(resolve)
}

/// The current theme's artwork for a desktop action.
pub(crate) fn action_icon(action: &clarion_app_catalog::DesktopAction) -> Option<PathBuf> {
    action.icon.as_deref().and_then(resolve)
}

/// Resolve a freedesktop icon name to a real file on the theme paths.
///
/// The resolved theme is the selected desktop theme plus the shell's
/// all-installed-themes fallback. Answers are cached per theme in the
/// clarion-theme resolver.
pub(crate) fn resolve(name: &str) -> Option<PathBuf> {
    let theme = theme();
    RESOLVER.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_none_or(|(active, _)| active != &theme) {
            let environment: HashMap<String, String> = std::env::vars().collect();
            let resolver = clarion_theme::IconResolver::with_theme(
                &environment,
                &theme,
                clarion_theme::IconPolicy::Desktop,
            )
            .with_cache(
                clarion_xdg::cache::CachePolicy::from_env(&environment)
                    .cache()
                    .cloned(),
            );
            *slot = Some((theme, resolver));
        }
        slot.as_mut().unwrap().1.resolve(name, RASTER as u32)
    })
}

thread_local! {
    static RESOLVER: RefCell<Option<(String, clarion_theme::IconResolver)>> =
        const { RefCell::new(None) };
}

#[cfg(test)]
fn resolve_uncached(name: &str) -> Option<PathBuf> {
    let environment: HashMap<String, String> = std::env::vars().collect();
    let mut resolver = clarion_theme::IconResolver::with_theme(
        &environment,
        &theme(),
        clarion_theme::IconPolicy::Desktop,
    )
    .with_cache(
        clarion_xdg::cache::CachePolicy::from_env(&environment)
            .cache()
            .cloned(),
    );
    resolver.resolve(name, RASTER as u32)
}

// ------------------------------------------------------------ fallbacks ----

/// A shell-owned asset, resolved from the install prefix or the source tree.
pub(crate) fn asset(filename: &str) -> PathBuf {
    let prefix = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().and_then(|p| p.parent()).map(|p| p.to_path_buf()));
    let executable = prefix.as_ref().map(|p| p.join("assets/icons"));
    let system = prefix.map(|p| p.join("share/clarion-shell/icons"));
    for root in executable.into_iter().chain(system).chain([
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/icons"),
        PathBuf::from("/usr/share/clarion-shell/icons"),
        PathBuf::from("/usr/local/share/clarion-shell/icons"),
    ]) {
        let path = root.join(filename);
        if path.is_file() {
            return path;
        }
    }
    PathBuf::from(filename)
}

/// The bundled vector behind a name, e.g. `bell-off` → `bell-off.svg`.
/// Callers use both forms (`bell-off` and `bell-off.svg`), so the extension is
/// added only when it is missing.
pub(crate) fn asset_svg(name: &str) -> PathBuf {
    if name.ends_with(".svg") {
        asset(name)
    } else {
        asset(&format!("{name}.svg"))
    }
}

/// The symbolic icon the desktop theme provides for a bundled glyph, or
/// `None` when the glyph has no common theme counterpart and always draws
/// from the bundled assets.
pub(crate) fn symbolic(asset: &str) -> Option<&'static str> {
    Some(match asset {
        "x.svg" => "window-close-symbolic",
        "wine.svg" => "wine-symbolic",
        "launchpad.svg" => "software-store-symbolic",
        "grid.svg" => "view-app-grid-symbolic",
        "chevron-down.svg" => "pan-down-symbolic",
        "chevron-right.svg" => "pan-end-symbolic",
        "bell.svg" => "bell-symbolic",
        "bell" => "notifications-symbolic",
        "bell-off" => "notifications-disabled-symbolic",
        "sun.svg" => "weather-clear-symbolic",
        "moon.svg" => "weather-clear-night-symbolic",
        "speaker.svg" => "audio-volume-high-symbolic",
        "speaker-muted.svg" => "audio-volume-muted-symbolic",
        "sliders.svg" => "sliders-symbolic",
        "settings.svg" => "settings-symbolic",
        "clipboard.svg" => "edit-paste-symbolic",
        "search.svg" => "system-search-symbolic",
        "display.svg" => "display-symbolic",
        "home.svg" => "user-home-symbolic",
        "downloads.svg" => "folder-download-symbolic",
        _ => return None,
    })
}

// -------------------------------------------------------- well-known dirs ----

/// The freedesktop place names of the well-known directories. `user-dirs.dirs`
/// names the actual paths; the spec's default names cover the keys the file
/// leaves out, so a minimal setup still finds Downloads, Pictures and friends.
const WELL_KNOWN_FOLDERS: [(&str, &str, &str); 8] = [
    ("XDG_DESKTOP_DIR", "Desktop", "folder-desktop"),
    ("XDG_DOWNLOAD_DIR", "Downloads", "folder-download"),
    ("XDG_TEMPLATES_DIR", "Templates", "folder-templates"),
    ("XDG_PUBLICSHARE_DIR", "Public", "folder-publicshare"),
    ("XDG_DOCUMENTS_DIR", "Documents", "folder-documents"),
    ("XDG_MUSIC_DIR", "Music", "folder-music"),
    ("XDG_PICTURES_DIR", "Pictures", "folder-pictures"),
    ("XDG_VIDEOS_DIR", "Videos", "folder-videos"),
];

/// The place icon of a well-known directory, or `None` for every ordinary
/// folder. The lookup canonicalizes once per path and then remembers the
/// answer, because icons are built every frame.
pub(crate) fn place(path: &Path) -> Option<&'static str> {
    static PLACES: OnceLock<Mutex<HashMap<PathBuf, Option<&'static str>>>> = OnceLock::new();
    let places = PLACES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(known) = places.lock().unwrap().get(path) {
        return *known;
    }
    let environment: HashMap<String, String> = std::env::vars().collect();
    let resolved = environment.get("HOME").map(PathBuf::from).and_then(|home| {
        let dirs = clarion_xdg::UserDirs::load(&environment)
            .map(|dirs| {
                dirs.iter()
                    .map(|(key, path)| (key.to_owned(), path.to_path_buf()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        place_name(path, &home, &dirs)
    });
    places.lock().unwrap().insert(path.to_owned(), resolved);
    resolved
}

/// The pure half of `place`: the home folder and the XDG user directories,
/// with `dirs` overriding the spec defaults.
fn place_name(path: &Path, home: &Path, dirs: &[(String, PathBuf)]) -> Option<&'static str> {
    let key = comparable(path);
    if key == comparable(home) {
        return Some("user-home");
    }
    for (name, default, icon) in WELL_KNOWN_FOLDERS {
        let dir = dirs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| home.join(default));
        if comparable(&dir) == key {
            return Some(icon);
        }
    }
    None
}

/// The form path comparisons use: the canonical path when the directory
/// exists, the path itself otherwise.
fn comparable(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

// -------------------------------------------------------------- artwork ----

/// One themed icon as encoded PNG bytes, ready for the rotation and preview
/// pipeline. The key already names the theme, so derived caches can use it.
#[derive(Clone)]
pub(crate) struct Artwork {
    pub key: String,
    pub png: Arc<Vec<u8>>,
}

/// A derived-artwork key to its bytes, or a timed miss.
type ArtworkCache = Mutex<ByteCache<String, (Option<Arc<Vec<u8>>>, Instant)>>;
static ARTWORK_CACHE: OnceLock<ArtworkCache> = OnceLock::new();

fn artwork_cache() -> &'static ArtworkCache {
    ARTWORK_CACHE.get_or_init(|| Mutex::new(ByteCache::new(ARTWORK_CACHE_BYTES, CACHE_ENTRIES)))
}

/// Memoize derived artwork bytes under a caller-chosen key. A miss is retried
/// after `RETRY_AFTER` because files apps fill caches while the shell runs.
pub(crate) fn cached(key: &str, load: impl FnOnce() -> Option<Vec<u8>>) -> Option<Arc<Vec<u8>>> {
    let cache = artwork_cache();
    if let Some((bytes, at)) = cache.lock().unwrap().get(&key.to_owned()) {
        if bytes.is_some() || at.elapsed() < RETRY_AFTER {
            return bytes;
        }
    }
    let bytes = load().map(Arc::new);
    let size = bytes.as_ref().map_or(0, |bytes| bytes.len());
    let mut cache = cache.lock().unwrap();
    cache.insert(key.to_owned(), (bytes.clone(), Instant::now()), size);
    drop(cache.take_evicted());
    bytes
}

pub(crate) fn remove_cached_prefix(prefix: &str) -> Vec<Arc<Vec<u8>>> {
    let mut cache = artwork_cache().lock().unwrap();
    let removed = cache.remove_where(|key| !key.starts_with(prefix));
    drop(cache.take_evicted());
    removed.into_iter().filter_map(|(bytes, _)| bytes).collect()
}

/// The theme's artwork for one freedesktop name, rasterized to PNG and cached.
pub(crate) fn artwork(name: &str) -> Option<Artwork> {
    let key = format!("theme:{}:{name}", theme());
    let png = cached(&key, || resolve(name).and_then(|path| rasterize(&path)))?;
    Some(Artwork { key, png })
}

/// An icon theme image whose encoded bytes live only in the cached `Image`.
/// A miss is retried after `RETRY_AFTER` for the same reason as [`cached`].
type ImageCache = Mutex<ByteCache<String, (Option<Arc<Image>>, Instant)>>;
static IMAGE_CACHE: OnceLock<ImageCache> = OnceLock::new();

fn image_cache() -> &'static ImageCache {
    IMAGE_CACHE.get_or_init(|| Mutex::new(ByteCache::new(IMAGE_CACHE_BYTES, CACHE_ENTRIES)))
}

pub(crate) fn image(name: &str) -> Option<Arc<Image>> {
    let key = format!("theme:{}:{name}", theme());
    let images = image_cache();
    if let Some((image, at)) = images.lock().unwrap().get(&key) {
        if image.is_some() || at.elapsed() < RETRY_AFTER {
            return image;
        }
    }
    let image = resolve(name)
        .and_then(|path| rasterize(&path))
        .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
    let size = image.as_ref().map_or(0, |image| image.bytes.len());
    images
        .lock()
        .unwrap()
        .insert(key, (image.clone(), Instant::now()), size);
    image
}

pub(crate) fn take_evicted_images() -> Vec<Arc<Image>> {
    image_cache()
        .lock()
        .unwrap()
        .take_evicted()
        .into_iter()
        .filter_map(|(image, _)| image)
        .collect()
}

/// The Dock's trash from the theme's places (`user-trash[-full]`). A theme
/// that only marks the empty state keeps that mark when full; `None` lets the
/// caller keep its bundled PNG.
pub(crate) fn trash(full: bool) -> Option<Arc<Image>> {
    let name = if full {
        "user-trash-full"
    } else {
        "user-trash"
    };
    image(name).or_else(|| image("user-trash"))
}

pub(crate) fn is_svg(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
}

/// Full-colour icon theme SVG → PNG, using the renderer GPUI already links.
fn rasterize(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    if is_svg(path) {
        render_svg(&bytes)
    } else {
        Some(bytes)
    }
}

pub(crate) fn render_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default()).ok()?;
    let source = tree.size();
    let longest = source.width().max(source.height());
    if longest <= 0. {
        return None;
    }
    let scale = RASTER / longest;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(RASTER as u32, RASTER as u32)?;
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(
        (RASTER - source.width() * scale) / 2.,
        (RASTER - source.height() * scale) / 2.,
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

/// Rasterise an SVG at an exact physical size, preserving its aspect ratio.
/// Dock magnification asks for a different size on every frame, so callers
/// bucket the target before calling this and cache the resulting image.
fn render_svg_at(bytes: &[u8], pixels: u32) -> Option<Vec<u8>> {
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default()).ok()?;
    let source = tree.size();
    let longest = source.width().max(source.height());
    if longest <= 0. {
        return None;
    }
    let scale = pixels as f32 / longest;
    let width = (source.width() * scale).round().max(1.) as u32;
    let height = (source.height() * scale).round().max(1.) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

/// Resize a raster icon to the requested physical box with a CPU filter, then
/// encode it as PNG. The GPU sampler has no mipmaps, so doing the downsample
/// here keeps Dock icon corners from aliasing.
fn raster_at(bytes: &[u8], pixels: u32) -> Option<Vec<u8>> {
    let image = ::image::load_from_memory(bytes).ok()?;
    let (width, height) = (image.width().max(1), image.height().max(1));
    let longest = width.max(height);
    let scale = pixels as f32 / longest as f32;
    let target_width = (width as f32 * scale).round().max(1.) as u32;
    let target_height = (height as f32 * scale).round().max(1.) as u32;
    let resized = image.resize_exact(
        target_width,
        target_height,
        ::image::imageops::FilterType::Lanczos3,
    );
    let mut encoded = std::io::Cursor::new(Vec::new());
    resized
        .write_to(&mut encoded, ::image::ImageFormat::Png)
        .ok()?;
    Some(encoded.into_inner())
}

/// Quantise a physical icon size so a continuously magnifying Dock reuses one
/// raster for many animation frames.
fn dock_pixels(pixels: u32) -> u32 {
    const BUCKET: u32 = 8;
    ((pixels.max(1) + BUCKET / 2) / BUCKET * BUCKET).clamp(8, 512)
}

/// A Dock icon rasterised for its actual physical size and cached as a GPUI
/// image. Unlike the generic `img(path)` path this does not hand GPUI a fixed
/// 2x SVG or a 128px PNG to rescale on every magnification frame.
type DockImageCache = Mutex<ByteCache<String, Arc<gpui::RenderImage>>>;
static DOCK_IMAGE_CACHE: OnceLock<DockImageCache> = OnceLock::new();

fn dock_image_cache() -> &'static DockImageCache {
    DOCK_IMAGE_CACHE.get_or_init(|| Mutex::new(ByteCache::new(DOCK_CACHE_BYTES, CACHE_ENTRIES)))
}

pub(crate) fn take_evicted_dock_images() -> Vec<Arc<gpui::RenderImage>> {
    dock_image_cache().lock().unwrap().take_evicted()
}

pub(crate) fn dock_image(path: &Path, physical_px: u32) -> Option<Arc<gpui::RenderImage>> {
    let pixels = dock_pixels(physical_px);
    let key = format!("dock:{}:{pixels}", path.to_string_lossy());
    let images = dock_image_cache();
    if let Some(cached) = images.lock().unwrap().get(&key) {
        return Some(cached);
    }
    let bytes = std::fs::read(path).ok()?;
    let png = if is_svg(path) {
        render_svg_at(&bytes, pixels)
    } else {
        raster_at(&bytes, pixels)
    }?;
    // Decode here rather than handing GPUI an `Image`: that route parses the
    // PNG on an asset task, so the first frames after a cold cache draw
    // nothing and a hovering Dock flickers.
    let mut rgba = ::image::load_from_memory(png.as_ref()).ok()?.into_rgba8();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let image = Arc::new(gpui::RenderImage::new(vec![::image::Frame::new(rgba)]));
    let (width, height) = {
        let size = image.size(0);
        (size.width.0.max(0) as usize, size.height.0.max(0) as usize)
    };
    let size = width.saturating_mul(height).saturating_mul(4);
    images.lock().unwrap().insert(key, image.clone(), size);
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_svg_rasterizes_to_png() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="24" height="24" fill="#ff0000"/></svg>"##;
        let png = render_svg(svg).expect("resvg renders a plain svg");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn dock_images_rasterise_to_the_physical_size_and_reuse_the_bucket() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("app.svg");
        std::fs::write(
            &path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="24" height="24" fill="#123456"/></svg>"##,
        )
        .unwrap();
        let first = dock_image(&path, 101).expect("the dock rasterises the icon");
        let second = dock_image(&path, 104).expect("the same bucket is reused");
        assert!(
            Arc::ptr_eq(&first, &second),
            "nearby physical sizes share one cache entry"
        );
        let size = first.size(0);
        assert!(
            (i32::from(size.width) - 104).abs() <= 8,
            "the raster follows the requested physical bucket: {size:?}"
        );
        assert_eq!(size.width, size.height);
    }

    #[test]
    fn embedded_raster_artwork_renders() {
        // Some MacTahoe place icons wrap an embedded PNG in an SVG `<image>`
        // (`user-trash-full` is one). Without resvg's `raster-images` feature
        // the wrapper parses fine but paints nothing, so the trash vanished
        // the moment it had contents.
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="64" height="64"><image xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACAQMAAABIeJ9nAAAAIGNIUk0AAHomAACAhAAA+gAAAIDoAAB1MAAA6mAAADqYAAAXcJy6UTwAAAADUExURf8AABniCTcAAAAHdElNRQfqCw0OCybF1gq0AAAAJXRFWHRkYXRlOmNyZWF0ZQAyMDI2LTExLTEzVDE0OjExOjM4KzAwOjAwrByORwAAACV0RVh0ZGF0ZTptb2RpZnkAMjAyNi0xMS0xM1QxNDoxMTozOCswMDowMN1BNvsAAAAodEVYdGRhdGU6dGltZXN0YW1wADIwMjYtMTEtMTNUMTQ6MTE6MzgrMDA6MDCKVBckAAAADElEQVQI12NgYGAAAAAEAAEnNCcKAAAAAElFTkSuQmCC" width="64" height="64"/></svg>"##;
        let png = render_svg(svg).expect("the wrapper parses");
        let image = ::image::load_from_memory_with_format(&png, ::image::ImageFormat::Png)
            .expect("the renderer emits a png")
            .to_rgba8();
        assert!(
            image.pixels().any(|pixel| pixel.0[3] > 0),
            "an embedded PNG must contribute pixels, not a transparent square"
        );
    }

    #[test]
    fn icon_theme_variant_follows_the_shell_appearance() {
        let installed = |name: &str| {
            matches!(
                name,
                "MacTahoe" | "MacTahoe-dark" | "Papirus" | "Papirus-Dark"
            )
        };
        assert_eq!(variant("MacTahoe", true, installed), "MacTahoe-dark");
        assert_eq!(variant("MacTahoe", false, installed), "MacTahoe");
        // A desktop that already selected the dark variant comes back to the
        // light one when the shell switches appearance.
        assert_eq!(variant("MacTahoe-dark", false, installed), "MacTahoe");
        assert_eq!(variant("MacTahoe-dark", true, installed), "MacTahoe-dark");
        // Both common spellings of the dark suffix are understood.
        assert_eq!(variant("Papirus", true, installed), "Papirus-Dark");
        assert_eq!(variant("Papirus-Dark", false, installed), "Papirus");
        // A theme without a dark variant is used exactly as installed.
        assert_eq!(variant("Adwaita", true, |_| false), "Adwaita");
    }

    #[test]
    fn asset_svg_accepts_a_name_with_its_extension() {
        let plain = asset_svg("chevron-right");
        let with_extension = asset_svg("chevron-right.svg");
        assert_eq!(
            plain, with_extension,
            "callers pass both names; the bundled asset must resolve either way"
        );
        assert!(
            with_extension.is_file(),
            "the tray and calendar chevrons must resolve to the real SVG"
        );
    }

    #[test]
    fn bundled_glyphs_borrow_their_theme_counterpart() {
        assert_eq!(symbolic("bell"), Some("notifications-symbolic"));
        assert_eq!(
            symbolic("bell-off"),
            Some("notifications-disabled-symbolic")
        );
        assert!(
            asset_svg("bell-off").is_file(),
            "themes without a disabled bell need the bundled fallback"
        );
        // Power profiles keep their bundled marks: the theme's 16 px status
        // glyphs turn to mush at the popup's size.
        for asset in ["power-saver.svg", "balanced.svg", "performance.svg"] {
            assert_eq!(symbolic(asset), None, "{asset} must stay bundled");
        }
    }

    #[test]
    fn resolution_rejects_names_that_escape_the_theme() {
        assert_eq!(resolve_uncached(""), None);
        assert_eq!(resolve_uncached("../etc/passwd"), None);
        assert_eq!(resolve_uncached("places/../../etc/passwd"), None);
    }

    #[test]
    fn well_known_folders_use_their_place_icons() {
        let home = Path::new("/home/me");
        assert_eq!(
            place_name(Path::new("/home/me"), home, &[]),
            Some("user-home")
        );
        assert_eq!(
            place_name(Path::new("/home/me/Downloads"), home, &[]),
            Some("folder-download")
        );
        assert_eq!(
            place_name(Path::new("/home/me/Pictures"), home, &[]),
            Some("folder-pictures")
        );
        assert_eq!(
            place_name(Path::new("/home/me/Desktop"), home, &[]),
            Some("folder-desktop")
        );
        // `user-dirs.dirs` moves the folder; the default name must not keep
        // answering for the old path.
        let dirs = vec![(
            "XDG_DOWNLOAD_DIR".to_owned(),
            PathBuf::from("/mnt/hoard/dl"),
        )];
        assert_eq!(
            place_name(Path::new("/mnt/hoard/dl"), home, &dirs),
            Some("folder-download")
        );
        assert_eq!(
            place_name(Path::new("/home/me/Downloads"), home, &dirs),
            None
        );
        // Ordinary folders keep the plain folder mark.
        assert_eq!(place_name(Path::new("/home/me/Projects"), home, &[]), None);
    }
}
