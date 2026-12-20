//! Live card textures and the mesh render path for the Stage Manager
//! rail.

use clarion_app_catalog::AppCatalog;
use clarion_config::CornerRadius;
use clarion_preferences::Preferences;
use clarion_theme::{configured_icon_theme, icon_theme_exists, variant, IconPolicy, IconResolver};
use clarion_xdg::Environment;
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{
    MemoryRenderBuffer, MemoryRenderBufferRenderElement,
};
use smithay::backend::renderer::element::utils::{
    Relocate, RelocateRenderElement, RescaleRenderElement,
};
use smithay::backend::renderer::element::{Id, Kind};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::utils::CommitCounter;
use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle, Scale, Size, Transform};

use crate::clarion_render_elements;
use crate::layout::scene_source::WindowLookup;
use crate::layout::{LayoutElement as _, LayoutElementRenderElement};
use crate::render_helpers::clipped_surface::ClippedSurfaceRenderElement;
use crate::render_helpers::mesh::MeshRenderElement;
use crate::render_helpers::renderer::ClarionRenderer;
use crate::render_helpers::vulkan::native::NativeRenderer;
use crate::render_helpers::vulkan::VulkanTexture;
use crate::render_helpers::RenderCtx;
use crate::window::mapped::{ToplevelTexture, ToplevelTextureSource};
use crate::window::Mapped;


use super::mesh::card_mesh_area_in;
use super::{StageManagerUi, StageRailPlan};

fn window_uvs<T: PartBackend>(
    vertices: &mut [crate::render_helpers::mesh::MeshVertex],
    source: &ToplevelTexture<T::TextureId>,
    texture: &T::TextureId,
) -> Size<f64, smithay::utils::Buffer> {
    let texture_size = T::texture_size(texture);
    let src = source.view.src;
    let area = source.buffer_size.to_f64();
    let rotated = matches!(
        source.transform,
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
    );
    let buffer_scale = if rotated {
        texture_size.w / area.h
    } else {
        texture_size.w / area.w
    };
    for vertex in vertices {
        let p = Point::<f64, Logical>::from((
            src.loc.x + f64::from(vertex.uv[0]) * src.size.w,
            src.loc.y + f64::from(vertex.uv[1]) * src.size.h,
        ));
        let b = p.to_buffer(Scale::from(buffer_scale), source.transform, &area);
        vertex.uv = [
            (b.x / texture_size.w) as f32,
            (if T::flip_y(texture) { 1. - b.y / texture_size.h } else { b.y / texture_size.h }) as f32,
        ];
    }
    texture_size
}

clarion_render_elements! {
    StageRailRenderElement<R> => {
        Thumbnail = RelocateRenderElement<RescaleRenderElement<LayoutElementRenderElement<R>>>,
        ClippedThumbnail =
            RelocateRenderElement<RescaleRenderElement<ClippedSurfaceRenderElement<R>>>,
        Mesh = MeshRenderElement,
        Button = MemoryRenderBufferRenderElement<R>,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum QuadKind { Window, Backing, FrontPlate, Plate(usize), Drop, Placeholder }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PartKind { FrontPlate, Plate, Drop, Placeholder, Solid }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct PartKey {
    part: PartKind,
    pub(super) size_px: (usize, usize),
    radius_px: usize,
    scale: u64,
    color: Option<[u8; 4]>,
}

#[derive(Debug, Default)]
pub(super) struct PartTexture {
    gles: Option<GlesTexture>,
    native: Option<VulkanTexture>,
    pub(super) last_used: u64,
}

pub(super) fn retain_recent_parts(cache: &mut std::collections::HashMap<PartKey, PartTexture>, frame: u64) {
    cache.retain(|_, entry| frame.wrapping_sub(entry.last_used) <= 1);
}

pub(super) fn retain_recent_quads<K>(cache: &mut std::collections::HashMap<K, u64>, frame: u64)
where
    K: std::hash::Hash + Eq,
{
    cache.retain(|_, last_used| frame.wrapping_sub(*last_used) <= 1);
}

pub(super) fn part_key(part: PartKind, size: Size<f64, Logical>, scale: f64, radius: f64, color: Option<[u8; 4]>) -> PartKey {
    let width = if part == PartKind::Solid { 1 } else { (size.w * scale).round().max(1.) as usize };
    let height = if part == PartKind::Solid { 1 } else { (size.h * scale).round().max(1.) as usize };
    let radius_px = (radius * scale).round().clamp(0., width.min(height) as f64 / 2.);
    PartKey { part, size_px: (width, height), radius_px: radius_px as usize,
        scale: scale.to_bits(), color }
}

// Test counters are thread-local: rendering happens synchronously on the
// calling thread, and the parallel test harness would otherwise let unrelated
// tests inflate another test's raster counts.
#[cfg(test)]
thread_local! {
    static STACK_PLATE_RASTERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CARD_OVERLAY_RASTERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PART_RASTER_MAX_W: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PART_RASTER_MAX_H: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn part_raster_counts() -> (usize, usize) {
    (
        STACK_PLATE_RASTERS.with(std::cell::Cell::get),
        CARD_OVERLAY_RASTERS.with(std::cell::Cell::get),
    )
}

#[cfg(test)]
pub(crate) fn reset_part_raster_max() {
    PART_RASTER_MAX_W.with(|v| v.set(0));
    PART_RASTER_MAX_H.with(|v| v.set(0));
}

#[cfg(test)]
pub(crate) fn part_raster_max() -> (usize, usize) {
    (
        PART_RASTER_MAX_W.with(std::cell::Cell::get),
        PART_RASTER_MAX_H.with(std::cell::Cell::get),
    )
}

pub(super) fn scale_part_rect(
    rect: Rectangle<f64, Logical>,
    raster: Size<f64, Logical>,
    geometry: Size<f64, Logical>,
) -> Rectangle<f64, Logical> {
    let sx = geometry.w / raster.w.max(1.);
    let sy = geometry.h / raster.h.max(1.);
    Rectangle::new(
        Point::from((rect.loc.x * sx, rect.loc.y * sy)),
        Size::from((rect.size.w * sx, rect.size.h * sy)),
    )
}

trait PartBackend: ClarionRenderer {
    fn get(part: &PartTexture) -> Option<Self::TextureId>;
    fn set(part: &mut PartTexture, texture: Self::TextureId);
    fn flip_y(texture: &Self::TextureId) -> bool;
    fn texture_size(texture: &Self::TextureId) -> Size<f64, smithay::utils::Buffer>;
}

impl PartBackend for GlesRenderer {
    fn get(part: &PartTexture) -> Option<GlesTexture> { part.gles.clone() }
    fn set(part: &mut PartTexture, texture: GlesTexture) { part.gles = Some(texture); }
    fn flip_y(texture: &GlesTexture) -> bool { texture.is_y_inverted() }
    fn texture_size(texture: &GlesTexture) -> Size<f64, smithay::utils::Buffer> {
        use smithay::backend::renderer::Texture as _;
        texture.size().to_f64()
    }
}

impl PartBackend for NativeRenderer {
    fn get(part: &PartTexture) -> Option<VulkanTexture> { part.native.clone() }
    fn set(part: &mut PartTexture, texture: VulkanTexture) { part.native = Some(texture); }
    fn flip_y(_: &VulkanTexture) -> bool { false }
    fn texture_size(texture: &VulkanTexture) -> Size<f64, smithay::utils::Buffer> {
        Size::from((f64::from(texture.width), f64::from(texture.height)))
    }
}

/// Resolves and rasterises application icons for grouped rail cards. The
/// compositor owns the rail, so it needs its own icon cache rather than
/// asking the Shell for thumbnail-sized pixels over IPC.
#[derive(Debug)]
pub(super) struct AppIconCache {
    resolver: Option<IconResolver>,
    catalog: Option<AppCatalog>,
    theme: Option<String>,
    theme_checked: std::time::Instant,
    badges: std::collections::HashMap<String, Option<(MemoryRenderBuffer, Size<f64, Logical>)>>,
}

fn effective_icon_theme(environment: &Environment) -> Option<String> {
    let base = configured_icon_theme(environment)?;
    // The Shell selects the dark/light variant from its own preference, which
    // is not always written back to GTK settings when the appearance toggle is
    // used. Mirror that choice here; a system theme change still changes
    // `base` and therefore the cache key.
    let dark = Preferences::load(environment, false)
        .map(|preferences| preferences.theme != "light")
        .unwrap_or(true);
    Some(variant(&base, dark, |name| {
        icon_theme_exists(environment, name)
    }))
}

impl Default for AppIconCache {
    fn default() -> Self {
        Self {
            resolver: None,
            catalog: None,
            theme: None,
            theme_checked: std::time::Instant::now(),
            badges: std::collections::HashMap::new(),
        }
    }
}

impl AppIconCache {
    fn refresh_theme_if_needed(&mut self) {
        // GTK icon themes are selected through files, not a wayland event.
        // A short TTL avoids reading the settings file every frame while still
        // picking up a live theme switch without restarting the compositor.
        if self.theme_checked.elapsed() < std::time::Duration::from_secs(1) {
            return;
        }
        self.theme_checked = std::time::Instant::now();
        let environment: Environment = std::env::vars().collect();
        let theme = effective_icon_theme(&environment);
        if self.theme != theme {
            self.theme = theme;
            self.resolver = None;
            self.badges.clear();
        }
    }

    fn resolver(&mut self) -> &mut IconResolver {
        let environment: Environment = std::env::vars().collect();
        let theme = self
            .theme
            .clone()
            .or_else(|| effective_icon_theme(&environment))
            .unwrap_or_else(|| "hicolor".to_owned());
        self.theme = Some(theme.clone());
        self.resolver.get_or_insert_with(|| {
            IconResolver::with_theme(&environment, &theme, IconPolicy::Desktop)
        })
    }

    fn badge(&mut self, app_id: &str) -> Option<(&MemoryRenderBuffer, Size<f64, Logical>)> {
        self.refresh_theme_if_needed();
        if app_id.is_empty() {
            return None;
        }
        if !self.badges.contains_key(app_id) {
            let name = app_id.strip_suffix(".desktop").unwrap_or(app_id);
            let mut path = self.resolver().resolve(name, 64);
            if path.is_none() {
                let environment: Environment = std::env::vars().collect();
                let catalog = self
                    .catalog
                    .get_or_insert_with(|| AppCatalog::load(&environment).unwrap_or_default());
                if let Some(icon_name) = catalog.icon_name_for_window(app_id) {
                    let icon_name = icon_name.to_owned();
                    path = self.resolver().resolve(&icon_name, 64);
                }
            }
            let badge = path.as_deref().and_then(rasterize_icon);
            self.badges.insert(app_id.to_owned(), badge);
        }
        self.badges
            .get(app_id)
            .and_then(|badge| badge.as_ref().map(|(buffer, size)| (buffer, *size)))
    }
}

fn rasterize_icon(path: &std::path::Path) -> Option<(MemoryRenderBuffer, Size<f64, Logical>)> {
    let bytes = std::fs::read(path).ok()?;
    let (rgba, width, height, premultiplied) = if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
    {
        let tree = resvg::usvg::Tree::from_data(
            &bytes,
            &resvg::usvg::Options::default(),
            &resvg::usvg::Resolvers::default(),
        )
        .ok()?;
        let width = tree.size().width().max(1.);
        let height = tree.size().height().max(1.);
        let mut pixmap = resvg::tiny_skia::Pixmap::new(64, 64)?;
        let scale = (64. / width).min(64. / height);
        let offset_x = (64. - width * scale) / 2.;
        let offset_y = (64. - height * scale) / 2.;
        let transform = resvg::tiny_skia::Transform::from_scale(scale, scale)
            .post_translate(offset_x, offset_y);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        (pixmap.data().to_vec(), 64, 64, true)
    } else {
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().ok()?;
        let mut rgba = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut rgba).ok()?;
        if info.color_type != png::ColorType::Rgba {
            return None;
        }
        rgba.truncate(info.buffer_size());
        (rgba, info.width, info.height, false)
    };
    let mut bgra = Vec::with_capacity(rgba.len());
    for pixel in rgba.chunks_exact(4) {
        let alpha = u32::from(pixel[3]);
        let premultiply = |channel: u8| {
            if premultiplied {
                channel
            } else {
                ((u32::from(channel) * alpha) / 255) as u8
            }
        };
        bgra.extend_from_slice(&[
            premultiply(pixel[2]),
            premultiply(pixel[1]),
            premultiply(pixel[0]),
            pixel[3],
        ]);
    }
    Some((
        MemoryRenderBuffer::from_slice(
            &bgra,
            Fourcc::Argb8888,
            (width as i32, height as i32),
            1,
            Transform::Normal,
            None,
        ),
        Size::from((f64::from(width), f64::from(height))),
    ))
}

impl StageManagerUi {
    /// Render the rail. `windows` resolves core identities to live windows.
    pub(crate) fn render_output<R: ClarionRenderer>(
        &self,
        plan: &StageRailPlan,
        output: &Output,
        windows: &dyn WindowLookup<Mapped>,
        mut ctx: RenderCtx<R>,
        push: &mut dyn FnMut(StageRailRenderElement<R>),
    ) {
        let frame = self.part_frame.get().wrapping_add(1);
        self.part_frame.set(frame);
        if plan.is_empty() {
            retain_recent_parts(&mut *self.part_textures.borrow_mut(), frame);
            retain_recent_quads(&mut *self.quad_last_used.borrow_mut(), frame);
            self.quad_ids.borrow_mut().retain(|key, _| self.quad_last_used.borrow().contains_key(key));
            return;
        }
        let output_scale = output.current_scale().fractional_scale();

        // The close badge is upright in screen space and must sit above the
        // affine card mesh. Scene passes are front-to-back, so it is pushed
        // before the cards.
        self.render_app_icons(plan, output_scale, windows, &mut ctx, push);
        // Card textures are previews, exactly like the Dock and MRU thumbnails:
        // render them through the screen-capture route so a `block-out-from`
        // window becomes its black placeholder (fill) or nothing at all (hide)
        // instead of leaking live contents into a cached card texture.
        ctx.target = crate::render_helpers::RenderTarget::ScreenCapture;
        let mut meshed = false;
        if let Some(mut gles) = ctx.as_gles() {
            if MeshRenderElement::is_available(gles.renderer) {
                self.render_cards_gles(plan, output_scale, windows, &mut gles, push);
                meshed = true;
            }
        }
        if !meshed {
            if let Some(mut native) = ctx.as_native() {
                self.render_cards_native(plan, output_scale, windows, &mut native, push);
                meshed = true;
            }
        }
        // Renderers without mesh support fall back to a flat, clipped card.
        if !meshed {
            self.render_cards_flat(plan, output, output_scale, windows, &mut ctx, push);
        }
        retain_recent_parts(&mut *self.part_textures.borrow_mut(), frame);
        retain_recent_quads(&mut *self.quad_last_used.borrow_mut(), frame);
        self.quad_ids.borrow_mut().retain(|key, _| self.quad_last_used.borrow().contains_key(key));
    }

    fn render_app_icons<R: ClarionRenderer>(
        &self,
        plan: &StageRailPlan,
        output_scale: f64,
        windows: &dyn WindowLookup<Mapped>,
        ctx: &mut RenderCtx<'_, R>,
        push: &mut dyn FnMut(StageRailRenderElement<R>),
    ) {
        let mut icons = self.app_icons.borrow_mut();
        for card in &plan.icon_cards {
            let mut app_ids: Vec<String> = Vec::new();
            for core_id in &card.members {
                let Some(window) = windows.window(*core_id) else {
                    continue;
                };
                let app_id = window.session_identity().0;
                if !app_id.is_empty() && !app_ids.contains(&app_id) {
                    app_ids.push(app_id);
                }
            }
            if app_ids.is_empty() {
                continue;
            }
            if card.alpha <= 0.01 {
                // Resolve and rasterize now, while the card is still hidden, so
                // the first visible frame after the flight has its icons ready.
                for app_id in &app_ids {
                    let _ = icons.badge(app_id);
                }
                continue;
            }
            let icon_size = (card.geometry.size.h * 0.24).clamp(24., 48.);
            // Follow the card's projected bottom edge: the right side recedes
            // vertically and compresses horizontally by the same affine the
            // mesh uses, so the icon row does not read as a flat sticker on a
            // tilted card.
            let cos = card.angle.cos().abs().max(0.2);
            let tan = card.angle.tan();
            // Keep the row inside the card so it never hugs the screen edge;
            // shrink the step only when the row would overflow the card.
            let pad = (card.geometry.size.w * 0.06).clamp(4., 10.);
            let start_x = card.geometry.loc.x + pad;
            let available = (card.geometry.size.w - pad * 2. - icon_size * cos).max(1.);
            let step = if app_ids.len() > 1 {
                (icon_size * 0.86 * cos).min((available / (app_ids.len() - 1) as f64).max(1.))
            } else {
                0.
            };
            let bottom_y = card.geometry.loc.y + card.geometry.size.h - icon_size * 0.64;
            for (index, app_id) in app_ids.iter().enumerate().rev() {
                let Some((buffer, source)) = icons.badge(app_id) else {
                    continue;
                };
                let alpha = plan.alpha * card.alpha;
                let x = start_x + step * index as f64;
                let y = bottom_y + (x - start_x) * tan * self.tuning.shear;
                let location = Point::<f64, smithay::utils::Physical>::from((
                    x * output_scale,
                    y * output_scale,
                ));
                let glyph = Size::from((
                    (icon_size * cos).round() as i32,
                    icon_size.round() as i32,
                ));
                if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                    ctx.renderer,
                    location,
                    buffer,
                    Some(alpha),
                    Some(Rectangle::from_size(source)),
                    Some(glyph),
                    Kind::Unspecified,
                ) {
                    push(StageRailRenderElement::Button(element));
                }
            }
        }
    }

    fn render_cards_gles<R: ClarionRenderer>(
        &self, plan: &StageRailPlan, scale: f64,
        windows: &dyn WindowLookup<Mapped>, ctx: &mut RenderCtx<'_, GlesRenderer>,
        push: &mut dyn FnMut(StageRailRenderElement<R>),
    ) {
        self.render_live_cards(plan, scale, windows, ctx.renderer, push, MeshRenderElement::new);
    }

    fn render_cards_native<R: ClarionRenderer>(
        &self, plan: &StageRailPlan, scale: f64,
        windows: &dyn WindowLookup<Mapped>, ctx: &mut RenderCtx<'_, NativeRenderer>,
        push: &mut dyn FnMut(StageRailRenderElement<R>),
    ) {
        self.render_live_cards(plan, scale, windows, ctx.renderer, push, MeshRenderElement::new_vulkan);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_live_cards<R: ClarionRenderer, T: PartBackend>(
        &self, plan: &StageRailPlan, scale: f64,
        windows: &dyn WindowLookup<Mapped>, renderer: &mut T,
        push: &mut dyn FnMut(StageRailRenderElement<R>),
        mesh: impl Fn(Id, CommitCounter, T::TextureId, Size<f64, smithay::utils::Buffer>,
            Rectangle<f64, Logical>, Vec<crate::render_helpers::mesh::MeshVertex>, f32, Kind) -> MeshRenderElement,
    ) {
        for card in &plan.cards {
            if card.alpha <= 0.001 { continue; }
            let alpha = plan.alpha * card.alpha;
            let draw = |kind: QuadKind, rect: Rectangle<f64, Logical>, texture: T::TextureId,
                            used: Size<f64, smithay::utils::Buffer>, commit: CommitCounter, radius: bool,
                            push: &mut dyn FnMut(StageRailRenderElement<R>)| {
                let Some((area, vertices)) = card_mesh_area_in(card, self.tuning.shear, rect) else { return; };
                let id = self.quad_id(card.core_id, kind, card.front, card.privacy);
                let element = mesh(id, commit, texture, used, area, vertices, alpha, Kind::Unspecified);
                push(StageRailRenderElement::Mesh(if radius {
                    element.with_corner_radius(self.tuning.radius as f32, rect.size)
                } else { element }));
            };
            let slot = card.slot_size;
            let scale_rect = |rect| scale_part_rect(rect, slot, card.geometry.size);
            if card.plate {
                if let Some((texture, used)) = self.part_texture(renderer, PartKind::Plate, slot, scale, self.tuning.radius, None) {
                    draw(QuadKind::Plate(0), Rectangle::from_size(card.geometry.size), texture, used, CommitCounter::default(), false, push);
                }
                continue;
            }
            let front = card.front;
            let mapped = front.and_then(|id| windows.window(id));
            let window_size = mapped.map(|m| m.size().to_f64()).unwrap_or_else(|| Size::from((0., 0.)));
            let parts = super::card_parts(slot, window_size, card.members.len(), card.drop_target);
            if let Some(rect) = parts.drop_target {
                if let Some((texture, used)) = self.part_texture(renderer, PartKind::Drop, rect.size, scale, self.tuning.radius, None) {
                    draw(QuadKind::Drop, scale_rect(rect), texture, used, CommitCounter::default(), false, push);
                }
            }
            let rect = if card.workspace.is_none() {
                Some(Rectangle::from_size(slot))
            } else {
                super::card_window_rect(slot, window_size, card.members.len())
            };
            let mut window_drawn = false;
            if let Some(rect) = rect {
                let rect = scale_rect(rect);
                let source = match card.privacy {
                    super::CardPrivacy::Normal => mapped.and_then(|mapped| mapped.toplevel_texture(renderer)),
                    super::CardPrivacy::Fill => None,
                    super::CardPrivacy::Hide => None,
                };
                if card.privacy == super::CardPrivacy::Fill {
                    if let Some((texture, used)) = self.part_texture(renderer, PartKind::Solid, Size::from((1., 1.)), scale, 0., Some([0, 0, 0, 255])) {
                        draw(QuadKind::Window, rect, texture, used, CommitCounter::default(), true, push);
                        window_drawn = true;
                    }
                } else if let Some(source) = source {
                    let texture = match &source.source {
                        ToplevelTextureSource::Texture(texture) => Some(texture.clone()),
                        ToplevelTextureSource::Solid(color) => {
                            let color = color.components().map(|v| (v * 255.).round().clamp(0., 255.) as u8);
                            let bgra = [color[2], color[1], color[0], color[3]];
                            self.part_texture(renderer, PartKind::Solid, Size::from((1., 1.)), scale, 0., Some(bgra)).map(|(texture, _)| texture)
                        }
                    };
                    if let Some(texture) = texture {
                        let Some((area, mut vertices)) = card_mesh_area_in(card, self.tuning.shear, rect) else { continue; };
                        let used = if matches!(source.source, ToplevelTextureSource::Texture(_)) {
                            window_uvs::<T>(&mut vertices, &source, &texture)
                        } else {
                            T::texture_size(&texture)
                        };
                        let backing_vertices = vertices.clone();
                        let id = self.quad_id(card.core_id, QuadKind::Window, card.front, card.privacy);
                        push(StageRailRenderElement::Mesh(
                            mesh(id, source.commit, texture, used, area, vertices, alpha, Kind::Unspecified)
                                .with_corner_radius(self.tuning.radius as f32, rect.size)
                        ));
                        // Clients that round their own window corners bake the
                        // transparency into the buffer; scaled down into a card
                        // that radius nearly vanishes. A rounded backing of the
                        // card's plate colour sits behind the window, so the
                        // visible corner keeps the card radius for the whole
                        // flight instead of shrinking with the window.
                        if let Some((backing, backing_used)) = self.part_texture(
                            renderer,
                            PartKind::Solid,
                            Size::from((1., 1.)),
                            scale,
                            0.,
                            Some([36, 28, 25, 255]),
                        ) {
                            let id = self.quad_id(card.core_id, QuadKind::Backing, card.front, card.privacy);
                            push(StageRailRenderElement::Mesh(
                                mesh(id, CommitCounter::default(), backing, backing_used, area, backing_vertices, alpha, Kind::Unspecified)
                                    .with_corner_radius(self.tuning.radius as f32, rect.size)
                            ));
                        }
                        window_drawn = true;
                    }
                }
            }
            if let Some(rect) = parts.front_plate {
                if let Some((texture, used)) = self.part_texture(renderer, PartKind::FrontPlate, rect.size, scale, self.tuning.radius, None) {
                    draw(QuadKind::FrontPlate, scale_rect(rect), texture, used, CommitCounter::default(), false, push);
                }
            }
            for (index, rect) in parts.plates.into_iter().enumerate() {
                if let Some((texture, used)) = self.part_texture(renderer, PartKind::Plate, rect.size, scale, self.tuning.radius, None) {
                    draw(QuadKind::Plate(index), scale_rect(rect), texture, used, CommitCounter::default(), false, push);
                }
            }
            if let Some(rect) = parts.placeholder.or_else(|| (!window_drawn && card.members.len() <= 1).then(|| Rectangle::from_size(slot))) {
                if let Some((texture, used)) = self.part_texture(renderer, PartKind::Placeholder, rect.size, scale, self.tuning.radius, None) {
                    draw(QuadKind::Placeholder, scale_rect(rect), texture, used, CommitCounter::default(), false, push);
                }
            }
        }
    }

    fn quad_id(&self, core: u64, kind: QuadKind, front: Option<u64>, privacy: super::CardPrivacy) -> Id {
        let identity = if kind == QuadKind::Window { (front, privacy) } else { (None, super::CardPrivacy::Normal) };
        let core = if kind == QuadKind::Window { front.unwrap_or(core) } else { core };
        let key = (core, kind, identity.0, identity.1);
        self.quad_last_used.borrow_mut().insert(key, self.part_frame.get());
        self.quad_ids.borrow_mut().entry(key).or_insert_with(Id::new).clone()
    }

    fn part_texture<T: PartBackend>(
        &self, renderer: &mut T, part: PartKind, size: Size<f64, Logical>, scale: f64,
        radius: f64, color: Option<[u8; 4]>,
    ) -> Option<(T::TextureId, Size<f64, smithay::utils::Buffer>)> {
        let key = part_key(part, size, scale, radius, color);
        let (width, height) = key.size_px;
        let radius_px = key.radius_px as f64;
        let mut cache = self.part_textures.borrow_mut();
        let entry = cache.entry(key).or_default();
        entry.last_used = self.part_frame.get();
        let texture = T::get(entry);
        let texture = match texture {
            Some(texture) => texture,
            None => {
                let bytes = match part {
                    PartKind::FrontPlate | PartKind::Plate => stack_plate_pixels(width, height, radius_px, scale, part == PartKind::FrontPlate),
                    PartKind::Placeholder | PartKind::Drop => card_overlay_pixels(width, height, radius_px, scale, part == PartKind::Placeholder, part == PartKind::Drop),
                    PartKind::Solid => color?.to_vec(),
                };
                let texture = renderer.import_memory(&bytes, Fourcc::Argb8888, (width as i32, height as i32).into(), false).ok()?;
                T::set(entry, texture.clone());
                texture
            }
        };
        Some((texture, Size::from((width as f64, height as f64))))
    }

    fn render_cards_flat<R: ClarionRenderer>(
        &self,
        plan: &StageRailPlan,
        _output: &Output,
        output_scale: f64,
        windows: &dyn WindowLookup<Mapped>,
        ctx: &mut RenderCtx<'_, R>,
        push: &mut dyn FnMut(StageRailRenderElement<R>),
    ) {
        let clip_shader = ClippedSurfaceRenderElement::clip_program(ctx.renderer);
        for card in &plan.cards {
            if card.alpha <= 0.001 {
                continue;
            }
            let Some(core_id) = card.front.or_else(|| card.members.first().copied()) else {
                continue;
            };
            let Some(mapped) = windows.window(core_id) else {
                continue;
            };
            let size = mapped.size().to_f64();
            if size.w < 1. || size.h < 1. {
                continue;
            }
            let geo = card.geometry;
            if geo.size.w < 1. || geo.size.h < 1. {
                continue;
            }
            // Without a mesh, fit the window into the slot and apply a flat
            // horizontal approximation of the rotation.
            let flat = card.angle.cos().abs().clamp(0.02, 1.);
            let fit = (geo.size.w / size.w).min(geo.size.h / size.h).max(0.01);
            let thumb = Scale::from(fit * flat);
            let content: Size<f64, Logical> = Size::from((size.w * thumb.x, size.h * thumb.y));
            let offset =
                Point::from(((geo.size.w - content.w) / 2., (geo.size.h - content.h) / 2.));
            let window_geo = Rectangle::from_size(size);
            let radius =
                CornerRadius::from((self.tuning.radius / thumb.y.max(f64::EPSILON)) as f32);
            let location = (geo.loc + offset).to_physical_precise_round(output_scale);
            mapped.render_normal(
                ctx.r(),
                Point::from((0., 0.)),
                Scale::from(output_scale),
                plan.alpha * card.alpha,
                &mut |elem| match elem {
                    LayoutElementRenderElement::Wayland(elem) => {
                        let clip = clip_shader.clone().filter(|_| {
                            ClippedSurfaceRenderElement::will_clip(
                                &elem,
                                Scale::from(output_scale),
                                window_geo,
                                radius,
                            )
                        });
                        match clip {
                            Some(shader) => {
                                let elem = ClippedSurfaceRenderElement::new(
                                    elem,
                                    Scale::from(output_scale),
                                    window_geo,
                                    shader,
                                    radius,
                                );
                                let elem = RescaleRenderElement::from_element(
                                    elem,
                                    Point::<i32, smithay::utils::Physical>::from((0, 0)),
                                    thumb,
                                );
                                push(StageRailRenderElement::ClippedThumbnail(
                                    RelocateRenderElement::from_element(
                                        elem,
                                        location,
                                        Relocate::Relative,
                                    ),
                                ));
                            }
                            None => {
                                let elem = RescaleRenderElement::from_element(
                                    LayoutElementRenderElement::Wayland(elem),
                                    Point::<i32, smithay::utils::Physical>::from((0, 0)),
                                    thumb,
                                );
                                push(StageRailRenderElement::Thumbnail(
                                    RelocateRenderElement::from_element(
                                        elem,
                                        location,
                                        Relocate::Relative,
                                    ),
                                ));
                            }
                        }
                    }
                    other => {
                        let elem = RescaleRenderElement::from_element(
                            other,
                            Point::<i32, smithay::utils::Physical>::from((0, 0)),
                            thumb,
                        );
                        push(StageRailRenderElement::Thumbnail(
                            RelocateRenderElement::from_element(elem, location, Relocate::Relative),
                        ));
                    }
                },
            );
        }
    }

}

pub(super) fn stack_plate_pixels(
    width: usize,
    height: usize,
    radius: f64,
    scale: f64,
    opaque: bool,
) -> Vec<u8> {
    #[cfg(test)]
    {
        STACK_PLATE_RASTERS.with(|v| v.set(v.get() + 1));
        PART_RASTER_MAX_W.with(|v| v.set(v.get().max(width)));
        PART_RASTER_MAX_H.with(|v| v.set(v.get().max(height)));
    }
    let width_f = width as f64;
    let height_f = height as f64;
    let border = (1.5 * scale).max(1.);
    let fill_color = [0.10, 0.11, 0.14];
    let border_color = [0.90, 0.90, 0.95];
    let mut bytes = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let px = x as f64 + 0.5;
            let py = y as f64 + 0.5;
            let outer = rounded_rect_coverage(px, py, width_f, height_f, radius);
            let inner = rounded_rect_coverage(
                px,
                py,
                (width_f - border * 2.).max(1.),
                (height_f - border * 2.).max(1.),
                (radius - border).max(0.),
            );
            let mut out = [0_f32; 4];
            // The focused front card must be opaque so the plates behind it
            // cannot show through its letterboxed margins. The plates behind
            // it are glass: half transparent over the wallpaper.
            over(&mut out, fill_color, outer * if opaque { 1.0 } else { 0.5 });
            over(&mut out, border_color, (outer - inner).max(0.) * 0.22);
            let alpha = (out[3] * 255.).round().clamp(0., 255.) as u8;
            let channel = |value: f32| (value * 255.).round().clamp(0., 255.) as u8;
            bytes.extend_from_slice(&[channel(out[2]), channel(out[1]), channel(out[0]), alpha]);
        }
    }
    bytes
}

pub(super) fn card_overlay_pixels(
    width: usize,
    height: usize,
    radius: f64,
    scale: f64,
    empty: bool,
    drop_target: bool,
) -> Vec<u8> {
    #[cfg(test)]
    {
        CARD_OVERLAY_RASTERS.with(|v| v.set(v.get() + 1));
        PART_RASTER_MAX_W.with(|v| v.set(v.get().max(width)));
        PART_RASTER_MAX_H.with(|v| v.set(v.get().max(height)));
    }
    let width_f = width as f64;
    let height_f = height as f64;
    let border = (1.5 * scale).max(1.);
    let fill_color = if drop_target {
        [0.18, 0.38, 0.72]
    } else {
        [0.10, 0.11, 0.14]
    };
    let fill_alpha = if drop_target {
        0.10
    } else if empty {
        0.34
    } else {
        0.
    };
    let border_color = if drop_target {
        [0.38, 0.72, 1.0]
    } else {
        [0.90, 0.90, 0.95]
    };
    let border_alpha = if drop_target {
        0.95
    } else if empty {
        0.28
    } else {
        0.
    };
    let plus_alpha = if empty { 0.80 } else { 0. };
    let center_x = width_f / 2.;
    let center_y = height_f / 2.;
    let plus_arm = width_f.min(height_f) * 0.13;
    let plus_stroke = (width_f.min(height_f) * 0.035).max(1.5);
    let mut bytes = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let px = x as f64 + 0.5;
            let py = y as f64 + 0.5;
            let outer = rounded_rect_coverage(px, py, width_f, height_f, radius);
            let inner = rounded_rect_coverage(
                px,
                py,
                (width_f - border * 2.).max(1.),
                (height_f - border * 2.).max(1.),
                (radius - border).max(0.),
            );
            let mut out = [0_f32; 4];
            if fill_alpha > 0. {
                over(&mut out, fill_color, outer * fill_alpha);
            }
            if border_alpha > 0. {
                over(
                    &mut out,
                    border_color,
                    (outer - inner).max(0.) * border_alpha,
                );
            }
            if plus_alpha > 0. {
                let plus = ((px - center_x).abs() <= plus_arm
                    && (py - center_y).abs() <= plus_stroke / 2.)
                    || ((py - center_y).abs() <= plus_arm
                        && (px - center_x).abs() <= plus_stroke / 2.);
                if plus {
                    over(&mut out, [1., 1., 1.], plus_alpha);
                }
            }
            let alpha = (out[3] * 255.).round().clamp(0., 255.) as u8;
            let channel = |value: f32| (value * 255.).round().clamp(0., 255.) as u8;
            bytes.extend_from_slice(&[channel(out[2]), channel(out[1]), channel(out[0]), alpha]);
        }
    }
    bytes
}

fn rounded_rect_coverage(x: f64, y: f64, width: f64, height: f64, radius: f64) -> f32 {
    let radius = radius.min(width / 2.).min(height / 2.);
    let qx = (x - width / 2.).abs() - (width / 2. - radius);
    let qy = (y - height / 2.).abs() - (height / 2. - radius);
    let outside = (qx.max(0.).powi(2) + qy.max(0.).powi(2)).sqrt();
    let distance = outside + qx.max(qy).min(0.) - radius;
    (-distance + 0.5).clamp(0., 1.) as f32
}

fn over(out: &mut [f32; 4], color: [f32; 3], alpha: f32) {
    let alpha = alpha.clamp(0., 1.);
    let inverse = 1. - alpha;
    out[0] = color[0] * alpha + out[0] * inverse;
    out[1] = color[1] * alpha + out[1] * inverse;
    out[2] = color[2] * alpha + out[2] * inverse;
    out[3] = alpha + out[3] * inverse;
}
