//! Offscreen card textures and the mesh render path for the Stage Manager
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
use smithay::backend::renderer::element::{Element as _, Id, Kind};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::utils::CommitCounter;
use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle, Scale, Size, Transform};

use crate::clarion_render_elements;
use crate::layout::scene_source::WindowLookup;
use crate::layout::{LayoutElement as _, LayoutElementRenderElement};
use crate::render_helpers::clipped_surface::ClippedSurfaceRenderElement;
use crate::render_helpers::mesh::MeshRenderElement;
use crate::render_helpers::offscreen::{NativeOffscreenBuffer, OffscreenBuffer};
use crate::render_helpers::renderer::ClarionRenderer;
use crate::render_helpers::vulkan::native::NativeRenderer;
use crate::render_helpers::vulkan::VulkanTexture;
use crate::render_helpers::RenderCtx;
use crate::window::Mapped;

use super::mesh::card_mesh_area_in;
use super::{stack_layout, StageManagerUi, StageRailPlan};

clarion_render_elements! {
    StageRailRenderElement<R> => {
        Thumbnail = RelocateRenderElement<RescaleRenderElement<LayoutElementRenderElement<R>>>,
        ClippedThumbnail =
            RelocateRenderElement<RescaleRenderElement<ClippedSurfaceRenderElement<R>>>,
        Mesh = MeshRenderElement,
        Button = MemoryRenderBufferRenderElement<R>,
    }
}

clarion_render_elements! {
    StageCardElement<R> => {
        Element = RelocateRenderElement<RescaleRenderElement<LayoutElementRenderElement<R>>>,
        Clipped = RelocateRenderElement<RescaleRenderElement<ClippedSurfaceRenderElement<R>>>,
        Image = MemoryRenderBufferRenderElement<R>,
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

/// Persistent offscreen card texture: the window content + rounded clip is
/// rendered once per frame, then sampled by the perspective mesh.
#[derive(Debug)]
pub(super) struct CardTexture {
    /// Output that owns this card. The compositor plans every output in one
    /// frame; keeping the owner here stops one output's prune from deleting a
    /// rail/flight texture that another output is still drawing.
    pub(super) output: Output,
    pub(super) core_id: u64,
    pub(super) id: Id,
    pub(super) commit: CommitCounter,
    pub(super) gles: OffscreenBuffer,
    pub(super) native: NativeOffscreenBuffer,
    /// Last rendered GLES sampling source, reused until the content or the
    /// card slot changes.
    pub(super) last_gles: Option<(GlesTexture, Size<f64, smithay::utils::Buffer>)>,
    /// Last rendered Vulkan sampling source.
    pub(super) last_native: Option<(VulkanTexture, Size<f64, smithay::utils::Buffer>)>,
    pub(super) rendered_at: Option<std::time::Instant>,
    pub(super) rendered_size: Option<Size<f64, Logical>>,
    pub(super) rendered_scale: Option<f64>,
    pub(super) rendered_members: Option<Vec<u64>>,
    pub(super) rendered_drop_target: Option<bool>,
    /// Baked corner radius of the last render. A collect flight animates it as
    /// its texture switches to card scale, so it is part of the cache key.
    pub(super) rendered_radius: Option<f64>,
    /// Visible content rect inside the card slot, in logical slot coordinates.
    /// The offscreen texture is trimmed to it, so the mesh must use it instead
    /// of the whole slot.
    pub(super) rendered_content: Option<Rectangle<f64, Logical>>,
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
        if plan.is_empty() {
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
                self.render_cards_gles(plan, output, output_scale, windows, &mut gles, push);
                meshed = true;
            }
        }
        if !meshed {
            if let Some(mut native) = ctx.as_native() {
                self.render_cards_native(plan, output, output_scale, windows, &mut native, push);
                meshed = true;
            }
        }
        // Renderers without mesh support fall back to a flat, clipped card.
        if !meshed {
            self.render_cards_flat(plan, output, output_scale, windows, &mut ctx, push);
        }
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
        &self,
        plan: &StageRailPlan,
        output: &Output,
        output_scale: f64,
        windows: &dyn WindowLookup<Mapped>,
        ctx: &mut RenderCtx<'_, GlesRenderer>,
        push: &mut dyn FnMut(StageRailRenderElement<R>),
    ) {
        // At most one periodic texture refresh per frame. When a workspace
        // flight ends, every card is older than the interval; refreshing them
        // all in one frame is the hitch right after the landing.
        let mut periodic_refresh_budget = plan.refresh_textures;
        for card in &plan.cards {
            let slot = card.texture_size;
            self.ensure_texture(output, card.core_id);
            let mut textures = self.textures.borrow_mut();
            let Some(texture) = textures
                .iter_mut()
                .find(|texture| texture.output == *output && texture.core_id == card.core_id)
            else {
                continue;
            };
            let structural = texture.last_gles.is_none()
                || texture.rendered_size != Some(slot)
                || texture.rendered_scale != Some(output_scale)
                || texture.rendered_members.as_deref() != Some(card.members.as_slice())
                || texture.rendered_drop_target != Some(card.drop_target)
                || texture.rendered_radius != Some(card.texture_radius);
            let periodic = plan.refresh_textures
                && texture.rendered_at.is_none_or(|at| {
                    at.elapsed().as_millis() as u64 >= self.tuning.texture_interval_ms
                });
            let stale = structural || (periodic && periodic_refresh_budget);
            if periodic && periodic_refresh_budget {
                periodic_refresh_budget = false;
            }
            if stale {
                let elements = collect_card_elements(
                    ctx,
                    CardMembers {
                        members: &card.members,
                        front: card.front,
                        plate: card.plate,
                    },
                    windows,
                    slot,
                    output_scale,
                    card.texture_radius,
                    card.drop_target,
                );
                if elements.is_empty() {
                    continue;
                }
                let rendered =
                    texture
                        .gles
                        .render(ctx.renderer, Scale::from(output_scale), &elements);
                match rendered {
                    Ok((rendered, _sync, _data)) => {
                        texture.last_gles = Some((rendered.texture().clone(), rendered.src().size));
                        texture.rendered_at = Some(std::time::Instant::now());
                        texture.rendered_size = Some(slot);
                        texture.rendered_scale = Some(output_scale);
                        texture.rendered_members = Some(card.members.clone());
                        texture.rendered_drop_target = Some(card.drop_target);
                        texture.rendered_radius = Some(card.texture_radius);
                        texture.rendered_content = Some(Rectangle::new(
                            rendered.offset(),
                            rendered.logical_size(),
                        ));
                        texture.commit.increment();
                    }
                    Err(error) => {
                        tracing::warn!("stage card offscreen render failed: {error:?}");
                        if texture.last_gles.is_none() {
                            continue;
                        }
                    }
                }
            }
            let Some((texture_id, src)) = &texture.last_gles else {
                continue;
            };
            if card.alpha <= 0.001 {
                // The texture is prepared above; only the invisible mesh is
                // skipped, so a landing card can fade in without a render hitch.
                continue;
            }
            // `card_mesh_area_in` works in the card's *geometry* space. The
            // offscreen content rect is in the texture/slot space, so scale it
            // by geometry/texture first (equal at rest, grown on hover). Flight
            // and plate cards draw their whole texture over the pose.
            let content = if card.workspace.is_some() {
                let raw = texture
                    .rendered_content
                    .unwrap_or_else(|| Rectangle::from_size(slot));
                let sx = card.geometry.size.w / slot.w.max(1.);
                let sy = card.geometry.size.h / slot.h.max(1.);
                Rectangle::new(
                    Point::from((raw.loc.x * sx, raw.loc.y * sy)),
                    Size::from((raw.size.w * sx, raw.size.h * sy)),
                )
            } else {
                Rectangle::from_size(card.geometry.size)
            };
            let Some((area, vertices)) =
                card_mesh_area_in(card, self.tuning.shear, content)
            else {
                continue;
            };
            push(StageRailRenderElement::Mesh(MeshRenderElement::new(
                texture.id.clone(),
                texture.commit,
                texture_id.clone(),
                *src,
                area,
                vertices,
                plan.alpha * card.alpha,
                Kind::Unspecified,
            )));
        }
    }

    fn render_cards_native<R: ClarionRenderer>(
        &self,
        plan: &StageRailPlan,
        output: &Output,
        output_scale: f64,
        windows: &dyn WindowLookup<Mapped>,
        ctx: &mut RenderCtx<'_, NativeRenderer>,
        push: &mut dyn FnMut(StageRailRenderElement<R>),
    ) {
        let mut periodic_refresh_budget = plan.refresh_textures;
        for card in &plan.cards {
            let slot = card.texture_size;
            self.ensure_texture(output, card.core_id);
            let mut textures = self.textures.borrow_mut();
            let Some(texture) = textures
                .iter_mut()
                .find(|texture| texture.output == *output && texture.core_id == card.core_id)
            else {
                continue;
            };
            let structural = texture.last_native.is_none()
                || texture.rendered_size != Some(slot)
                || texture.rendered_scale != Some(output_scale)
                || texture.rendered_members.as_deref() != Some(card.members.as_slice())
                || texture.rendered_drop_target != Some(card.drop_target)
                || texture.rendered_radius != Some(card.texture_radius);
            let periodic = plan.refresh_textures
                && texture.rendered_at.is_none_or(|at| {
                    at.elapsed().as_millis() as u64 >= self.tuning.texture_interval_ms
                });
            let stale = structural || (periodic && periodic_refresh_budget);
            if periodic && periodic_refresh_budget {
                periodic_refresh_budget = false;
            }
            if stale {
                let elements = collect_card_elements(
                    ctx,
                    CardMembers {
                        members: &card.members,
                        front: card.front,
                        plate: card.plate,
                    },
                    windows,
                    slot,
                    output_scale,
                    card.texture_radius,
                    card.drop_target,
                );
                if elements.is_empty() {
                    continue;
                }
                let rendered =
                    texture
                        .native
                        .render(ctx.renderer, Scale::from(output_scale), &elements);
                match rendered {
                    Ok((rendered, _sync, geometry, _states, _commit)) => {
                        let used =
                            Size::from((f64::from(geometry.size.w), f64::from(geometry.size.h)));
                        texture.last_native = Some((rendered, used));
                        texture.rendered_at = Some(std::time::Instant::now());
                        texture.rendered_size = Some(slot);
                        texture.rendered_scale = Some(output_scale);
                        texture.rendered_members = Some(card.members.clone());
                        texture.rendered_drop_target = Some(card.drop_target);
                        texture.rendered_radius = Some(card.texture_radius);
                        texture.rendered_content = Some(
                            geometry.to_f64().to_logical(Scale::from(output_scale)),
                        );
                        texture.commit.increment();
                    }
                    Err(error) => {
                        if !crate::render_helpers::vulkan::native::NativeError::is_backpressure(
                            error.as_ref(),
                        ) {
                            tracing::warn!(
                                "stage card native offscreen render failed: {error:?}"
                            );
                        }
                        if texture.last_native.is_none() {
                            continue;
                        }
                    }
                }
            }
            let Some((texture_id, used)) = &texture.last_native else {
                continue;
            };
            if card.alpha <= 0.001 {
                // The texture is prepared above; only the invisible mesh is
                // skipped, so a landing card can fade in without a render hitch.
                continue;
            }
            // `card_mesh_area_in` works in the card's *geometry* space. The
            // offscreen content rect is in the texture/slot space, so scale it
            // by geometry/texture first (equal at rest, grown on hover). Flight
            // and plate cards draw their whole texture over the pose.
            let content = if card.workspace.is_some() {
                let raw = texture
                    .rendered_content
                    .unwrap_or_else(|| Rectangle::from_size(slot));
                let sx = card.geometry.size.w / slot.w.max(1.);
                let sy = card.geometry.size.h / slot.h.max(1.);
                Rectangle::new(
                    Point::from((raw.loc.x * sx, raw.loc.y * sy)),
                    Size::from((raw.size.w * sx, raw.size.h * sy)),
                )
            } else {
                Rectangle::from_size(card.geometry.size)
            };
            let Some((area, vertices)) =
                card_mesh_area_in(card, self.tuning.shear, content)
            else {
                continue;
            };
            push(StageRailRenderElement::Mesh(MeshRenderElement::new_vulkan(
                texture.id.clone(),
                texture.commit,
                texture_id.clone(),
                *used,
                area,
                vertices,
                plan.alpha * card.alpha,
                Kind::Unspecified,
            )));
        }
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

    fn ensure_texture(&self, output: &Output, core_id: u64) {
        let mut textures = self.textures.borrow_mut();
        if !textures
            .iter()
            .any(|texture| texture.output == *output && texture.core_id == core_id)
        {
            textures.push(CardTexture {
                output: output.clone(),
                core_id,
                id: Id::new(),
                commit: CommitCounter::default(),
                gles: OffscreenBuffer::default(),
                native: NativeOffscreenBuffer::default(),
                last_gles: None,
                last_native: None,
                rendered_at: None,
                rendered_size: None,
                rendered_scale: None,
                rendered_members: None,
                rendered_drop_target: None,
                rendered_radius: None,
                rendered_content: None,
            });
        }
    }
}

/// The members of one card plus the member that owns the visible surface.
#[derive(Clone, Copy)]
struct CardMembers<'a> {
    members: &'a [u64],
    front: Option<u64>,
    /// Render a single stack plate: a collect flight's ghost layers use it.
    plate: bool,
}

/// Collect the card content scaled to the card size, clipped to rounded
/// corners, for an offscreen render.
fn collect_card_elements<R: ClarionRenderer>(
    ctx: &mut RenderCtx<'_, R>,
    card_members: CardMembers<'_>,
    windows: &dyn WindowLookup<Mapped>,
    slot: Size<f64, Logical>,
    output_scale: f64,
    corner_radius: f64,
    drop_target: bool,
) -> Vec<StageCardElement<R>> {
    let members = card_members.members;
    let front = card_members.front;
    if slot.w < 1. || slot.h < 1. {
        return Vec::new();
    }
    if card_members.plate {
        return stack_plate_element(
            ctx,
            slot,
            output_scale,
            corner_radius,
            Point::<i32, smithay::utils::Physical>::from((0, 0)),
            false,
        )
        .into_iter()
        .collect();
    }
    if members.is_empty() {
        return card_overlay_element(ctx, slot, output_scale, corner_radius, true, drop_target)
            .into_iter()
            .collect();
    }
    if members.len() == 1 {
        let Some(mapped) = windows.window(members[0]) else {
            return Vec::new();
        };
        let mut elements = Vec::new();
        // The offscreen scene list is front-to-back: the drop overlay is the
        // front-most element, then the window content.
        if drop_target {
            elements.extend(card_overlay_element(
                ctx,
                slot,
                output_scale,
                corner_radius,
                false,
                true,
            ));
        }
        elements.extend(collect_one_card_element(
            ctx,
            mapped,
            slot,
            output_scale,
            corner_radius,
            Point::<i32, smithay::utils::Physical>::from((0, 0)),
        ));
        return elements;
    }

    // A grouped card fans a small stack: only the focused member keeps its
    // window content; the members behind it are cheap rounded plates. The
    // stack depth is capped so the card cost cannot grow with the number of
    // windows in the workspace. The focused member is drawn last so it is the
    // visible surface card.
    let front = front
        .filter(|id| members.contains(id))
        .or_else(|| members.first().copied());
    let front_mapped = front.and_then(|id| windows.window(id));
    // The stack cards take the front window's aspect instead of the workspace
    // slot aspect. The focused card then reads as a window thumbnail (the
    // window fills it exactly) and the plates behind share the same shape,
    // rather than looking like a texture pasted inside a larger card. The
    // collect flight derives its trailing plate targets from the same layout.
    let front_size = front_mapped
        .map(|mapped| mapped.size().to_f64())
        .unwrap_or_else(|| Size::from((0., 0.)));
    let Some(layout) = stack_layout(slot, front_size, members.len()) else {
        return Vec::new();
    };
    let card = layout.card;
    let base_for = |index: usize| {
        let rect = layout.card_rect(index);
        Point::<i32, smithay::utils::Physical>::from((
            (rect.loc.x * output_scale).round() as i32,
            (rect.loc.y * output_scale).round() as i32,
        ))
    };
    let mut elements = Vec::new();
    let plates = layout.count.saturating_sub(1);
    // The offscreen scene list is front-to-back. The focused window is the
    // visible surface, so it goes first; its opaque plate sits behind it and
    // covers the stack plates, which trail further down and right.
    if drop_target {
        elements.extend(card_overlay_element(
            ctx,
            slot,
            output_scale,
            corner_radius,
            false,
            true,
        ));
    }
    if let Some(mapped) = front_mapped {
        elements.extend(collect_one_card_element(
            ctx,
            mapped,
            card,
            output_scale,
            corner_radius,
            base_for(0),
        ));
    }
    if let Some(plate) = stack_plate_element(
        ctx,
        card,
        output_scale,
        corner_radius,
        base_for(0),
        true,
    ) {
        elements.push(plate);
    }
    for index in 1..=plates {
        if let Some(plate) = stack_plate_element(
            ctx,
            card,
            output_scale,
            corner_radius,
            base_for(index),
            false,
        ) {
            elements.push(plate);
        }
    }
    elements
}

/// One rounded plate behind the focused window of a workspace card. The plate
/// is generated into the small card texture, never into a window-sized
/// texture, so stacked members cost almost nothing.
fn stack_plate_element<R: ClarionRenderer>(
    ctx: &mut RenderCtx<R>,
    size: Size<f64, Logical>,
    output_scale: f64,
    corner_radius: f64,
    base: Point<i32, smithay::utils::Physical>,
    opaque: bool,
) -> Option<StageCardElement<R>> {
    let px_w = (size.w * output_scale).round().max(1.) as usize;
    let px_h = (size.h * output_scale).round().max(1.) as usize;
    let radius = (corner_radius * output_scale).clamp(0., px_w.min(px_h) as f64 / 2.);
    let bytes = stack_plate_pixels(px_w, px_h, radius, output_scale, opaque);
    let buffer = MemoryRenderBuffer::from_slice(
        &bytes,
        Fourcc::Argb8888,
        (px_w as i32, px_h as i32),
        1,
        Transform::Normal,
        None,
    );
    MemoryRenderBufferRenderElement::from_buffer(
        ctx.renderer,
        Point::<f64, smithay::utils::Physical>::from((f64::from(base.x), f64::from(base.y))),
        &buffer,
        Some(1.),
        Some(Rectangle::from_size(Size::from((
            px_w as f64,
            px_h as f64,
        )))),
        Some(Size::from((
            size.w.round() as i32,
            size.h.round() as i32,
        ))),
        Kind::Unspecified,
    )
    .ok()
    .map(StageCardElement::Image)
}

pub(super) fn stack_plate_pixels(
    width: usize,
    height: usize,
    radius: f64,
    scale: f64,
    opaque: bool,
) -> Vec<u8> {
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

fn card_overlay_element<R: ClarionRenderer>(
    ctx: &mut RenderCtx<'_, R>,
    slot: Size<f64, Logical>,
    output_scale: f64,
    corner_radius: f64,
    empty: bool,
    drop_target: bool,
) -> Option<StageCardElement<R>> {
    let px_w = (slot.w * output_scale).round().max(1.) as usize;
    let px_h = (slot.h * output_scale).round().max(1.) as usize;
    let radius = (corner_radius * output_scale).clamp(0., px_w.min(px_h) as f64 / 2.);
    let bytes = card_overlay_pixels(px_w, px_h, radius, output_scale, empty, drop_target);
    let buffer = MemoryRenderBuffer::from_slice(
        &bytes,
        Fourcc::Argb8888,
        (px_w as i32, px_h as i32),
        1,
        Transform::Normal,
        None,
    );
    let src = Rectangle::from_size(Size::from((px_w as f64, px_h as f64)));
    MemoryRenderBufferRenderElement::from_buffer(
        ctx.renderer,
        Point::<f64, smithay::utils::Physical>::from((0., 0.)),
        &buffer,
        Some(1.),
        Some(src),
        Some(Size::from((slot.w.round() as i32, slot.h.round() as i32))),
        Kind::Unspecified,
    )
    .ok()
    .map(StageCardElement::Image)
}

pub(super) fn card_overlay_pixels(
    width: usize,
    height: usize,
    radius: f64,
    scale: f64,
    empty: bool,
    drop_target: bool,
) -> Vec<u8> {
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

fn collect_one_card_element<R: ClarionRenderer>(
    ctx: &mut RenderCtx<'_, R>,
    mapped: &Mapped,
    slot: Size<f64, Logical>,
    output_scale: f64,
    corner_radius: f64,
    base: Point<i32, smithay::utils::Physical>,
) -> Vec<StageCardElement<R>> {
    let size = mapped.size().to_f64();
    if size.w < 1. || size.h < 1. || slot.w < 1. || slot.h < 1. {
        return Vec::new();
    }
    let fit = (slot.w / size.w).min(slot.h / size.h).max(0.01);
    let thumb = Scale::from(fit);
    let content: Size<f64, Logical> = Size::from((size.w * fit, size.h * fit));
    let offset = Point::from((
        (((slot.w - content.w) / 2.) * output_scale).round() as i32 + base.x,
        (((slot.h - content.h) / 2.) * output_scale).round() as i32 + base.y,
    ));
    let window_geo = Rectangle::from_size(size);
    let radius = CornerRadius::from((corner_radius / fit.max(f64::EPSILON)) as f32);
    let clip_shader = ClippedSurfaceRenderElement::clip_program(ctx.renderer);
    let mut elements = Vec::new();
    mapped.render_normal(
        ctx.r(),
        Point::from((0., 0.)),
        Scale::from(output_scale),
        1.,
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
                        elements.push(StageCardElement::Clipped(
                            RelocateRenderElement::from_element(elem, offset, Relocate::Relative),
                        ));
                    }
                    None => {
                        let elem = RescaleRenderElement::from_element(
                            LayoutElementRenderElement::Wayland(elem),
                            Point::<i32, smithay::utils::Physical>::from((0, 0)),
                            thumb,
                        );
                        elements.push(StageCardElement::Element(
                            RelocateRenderElement::from_element(elem, offset, Relocate::Relative),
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
                elements.push(StageCardElement::Element(
                    RelocateRenderElement::from_element(elem, offset, Relocate::Relative),
                ));
            }
        },
    );
    elements
}
