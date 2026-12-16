//! Pane artwork. The bundled SVGs are rasterized once per process and handed
//! to GPUI as image sources, so colour artwork keeps its own palette (unlike
//! `svg`, which is tinted by the current text colour).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::prelude::*;
use gpui::{
    img, px, AnyElement, DevicePixels, Hsla, Image, ImageFormat, IntoElement,
    RenderImage, Size, SvgRenderer, SvgSize,
};

/// Rasterize at the physical size the sidebar actually paints. Downscaling a
/// large texture in GPUI's atlases is bilinear and has no mipmaps, so a 256 px
/// source drawn at 30 pt (60 device px) turns soft and aliased at the edges.
fn raster_size(size: f32, scale_factor: f32) -> u32 {
    (size * scale_factor).round().max(1.) as u32
}

pub const OVERVIEW: &str = "general";
pub const APPEARANCE: &str = "appearance";
pub const DOCK: &str = "dock";
pub const MENU_BAR: &str = "menu-bar";
pub const ACCESSIBILITY: &str = "accessibility";
pub const WINDOW_EFFECTS: &str = "animation";
pub const LAYOUT: &str = "window-layout";
pub const MISSION_CONTROL: &str = "mission-control";
pub const DISPLAYS: &str = "display";
pub const POWER: &str = "power";
pub const KEYBOARD: &str = "keyboard";
pub const TRACKPAD: &str = "trackpad";
pub const SYSTEM: &str = "system";

fn svg(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "general" => include_bytes!("../assets/icons/general.svg"),
        "animation" => include_bytes!("../assets/icons/animation.svg"),
        "appearance" => include_bytes!("../assets/icons/appearance.svg"),
        "dock" => include_bytes!("../assets/icons/dock.svg"),
        "menu-bar" => include_bytes!("../assets/icons/menu-bar.svg"),
        "accessibility" => include_bytes!("../assets/icons/accessibility.svg"),
        "window-layout" => include_bytes!("../assets/icons/window-layout.svg"),
        "mission-control" => include_bytes!("../assets/icons/mission-control.svg"),
        "display" => include_bytes!("../assets/icons/display.svg"),
        "power" => include_bytes!("../assets/icons/power.svg"),
        "keyboard" => include_bytes!("../assets/icons/keyboard.svg"),
        "system" => include_bytes!("../assets/icons/system.svg"),
        "external-link" => include_bytes!("../assets/icons/external-link.svg"),
        // The bundled file is named `track.svg`; keep the pane's public name.
        "trackpad" | "track" => include_bytes!("../assets/icons/track.svg"),
        _ => return None,
    })
}

/// The SVG renderer shared with GPUI. The settings icon cache is global, so
/// the app installs its renderer once before building any page.
static SVG_RENDERER: OnceLock<SvgRenderer> = OnceLock::new();

pub fn set_svg_renderer(renderer: SvgRenderer) {
    let _ = SVG_RENDERER.set(renderer);
}

fn svg_renderer() -> &'static SvgRenderer {
    SVG_RENDERER.get_or_init(|| {
        SvgRenderer::new(
            Arc::new(()),
            Arc::new(gpui::TextSystem::new(Arc::new(gpui::NoopTextSystem::new()))),
        )
    })
}

/// Full-colour SVG → PNG at `pixels` on the wide side, through the renderer
/// GPUI uses for images. Bundled artwork is square, so the result stays
/// `pixels × pixels`.
fn render_svg(bytes: &[u8], pixels: u32) -> Option<Vec<u8>> {
    if pixels == 0 {
        return None;
    }
    let renderer = svg_renderer();
    let parsed = renderer.parse_svg(bytes).ok()?;
    let size = SvgSize::Size(Size::new(
        DevicePixels(pixels as i32),
        DevicePixels(pixels as i32),
    ));
    let image = renderer.render_parsed(&parsed, size).ok()?;
    encode_png(&image)
}

fn encode_png(image: &RenderImage) -> Option<Vec<u8>> {
    let size = image.size(0);
    let width = size.width.0.max(0) as u32;
    let height = size.height.0.max(0) as u32;
    let mut bytes = image.as_bytes(0)?.to_vec();
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let rgba = ::image::RgbaImage::from_raw(width, height, bytes)?;
    let mut encoded = std::io::Cursor::new(Vec::new());
    rgba.write_to(&mut encoded, ::image::ImageFormat::Png)
        .ok()?;
    Some(encoded.into_inner())
}

type ImageCache = HashMap<(&'static str, u32), Option<Arc<Image>>>;

pub fn image(name: &'static str, pixels: u32) -> Option<Arc<Image>> {
    static CACHE: OnceLock<Mutex<ImageCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (name, pixels);
    if let Some(cached) = cache.lock().unwrap().get(&key) {
        return cached.clone();
    }
    let image = svg(name)
        .and_then(|bytes| render_svg(bytes, pixels))
        .map(|png| Arc::new(Image::from_bytes(ImageFormat::PNG, png)));
    cache.lock().unwrap().insert(key, image.clone());
    image
}

/// A monochrome Lucide-style action mark, tinted with the current theme ink.
/// `currentColor` is replaced before the SVG renderer sees it, so the same
/// asset works in both light and dark themes.
pub fn symbolic(name: &'static str, size: f32, color: Hsla) -> Option<Arc<Image>> {
    type Cache = HashMap<(&'static str, u32, u32), Option<Arc<Image>>>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let pixels = raster_size(size, 2.);
    let rgba = color.to_rgb();
    let key = (name, pixels, u32::from(rgba));
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(cached) = cache.lock().unwrap().get(&key) {
        return cached.clone();
    }
    let image = (|| {
        let source = std::str::from_utf8(svg(name)?).ok()?;
        let hex = format!(
            "#{:02x}{:02x}{:02x}",
            (rgba.r.clamp(0., 1.) * 255.).round() as u8,
            (rgba.g.clamp(0., 1.) * 255.).round() as u8,
            (rgba.b.clamp(0., 1.) * 255.).round() as u8,
        );
        let source = source.replace("currentColor", &hex);
        let png = render_svg(source.as_bytes(), pixels)?;
        Some(Arc::new(Image::from_bytes(ImageFormat::PNG, png)))
    })();
    cache.lock().unwrap().insert(key, image.clone());
    image
}

pub fn element(name: &'static str, size: f32, scale_factor: f32) -> AnyElement {
    match image(name, raster_size(size, scale_factor)) {
        Some(image) => img(image).size(px(size)).object_fit(gpui::ObjectFit::Contain).into_any_element(),
        None => gpui::div()
            .size(px(size))
            .rounded(px(size * 0.24))
            .bg(gpui::rgba(0x8e8e93ff))
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pane_svg_rasterizes_to_png() {
        for name in [
            "general",
            "animation",
            "appearance",
            "dock",
            "menu-bar",
            "accessibility",
            "window-layout",
            "mission-control",
            "display",
            "power",
            "keyboard",
            "trackpad",
            "system",
            "external-link",
        ] {
            let png = svg(name)
                .and_then(|bytes| render_svg(bytes, 60))
                .unwrap_or_else(|| panic!("{name} is missing or unreadable"));
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "{name} does not rasterize to PNG");
            assert_eq!(&png[16..20], &60u32.to_be_bytes(), "{name} width");
            assert_eq!(&png[20..24], &60u32.to_be_bytes(), "{name} height");
        }
    }
}
