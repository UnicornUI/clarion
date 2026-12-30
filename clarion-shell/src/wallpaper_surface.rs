// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    collections::HashMap,
    io::Write,
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use async_channel::{Receiver, Sender};
use image::{imageops::FilterType, DynamicImage, ImageReader};
use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_buffer, wl_compositor, wl_output, wl_region, wl_registry, wl_shm, wl_shm_pool,
        wl_surface,
    },
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::wp::alpha_modifier::v1::client::{
    wp_alpha_modifier_surface_v1, wp_alpha_modifier_v1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use crate::preferences::WallpaperTransition;
use crate::wallpapers::{relative_luminance, BarBand};

const WALLPAPER_NAMESPACE: &str = "clarion-wallpaper";
const MAX_WALLPAPER_PIXELS: u64 = 32 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct WallpaperSurface {
    tx: Sender<Command>,
    bands: Receiver<BarBand>,
    ready: Arc<AtomicBool>,
    /// Wakes the wallpaper thread from `poll(-1)` when a command is queued.
    wake: Option<Arc<OwnedFd>>,
}

impl WallpaperSurface {
    pub(crate) fn start(
        environment: HashMap<String, String>,
        initial: Option<PathBuf>,
        transition: WallpaperTransition,
        duration: Duration,
    ) -> Option<Self> {
        let (tx, rx) = async_channel::bounded(8);
        let (band_tx, bands) = async_channel::bounded(4);
        let ready = Arc::new(AtomicBool::new(false));
        let thread_ready = ready.clone();
        let wake = event_fd();
        let thread_wake = wake.clone();
        let thread = std::thread::Builder::new()
            .name("clarion-wallpaper".into())
            .spawn(move || {
                if let Err(error) = run(environment, rx, band_tx, thread_ready.clone(), thread_wake)
                {
                    eprintln!("clarion wallpaper surface stopped: {error:#}");
                }
                thread_ready.store(true, Ordering::Release);
            });
        if thread.is_err() {
            return None;
        }
        let _ = tx.try_send(Command::Set {
            path: initial,
            transition,
            duration,
        });
        ping(wake.as_deref());
        Some(Self {
            tx,
            bands,
            ready,
            wake,
        })
    }

    pub(crate) fn set(
        &self,
        path: Option<PathBuf>,
        transition: WallpaperTransition,
        duration: Duration,
    ) {
        let _ = self.tx.try_send(Command::Set {
            path,
            transition,
            duration,
        });
        ping(self.wake.as_deref());
    }

    pub(crate) fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub(crate) fn take_band(&self) -> Option<BarBand> {
        self.bands.try_recv().ok()
    }
}

/// The idle wake handle for the wallpaper thread. `None` when the kernel has
/// no eventfd, in which case the loop keeps its fixed 25 ms cadence.
fn event_fd() -> Option<Arc<OwnedFd>> {
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    (fd >= 0).then(|| Arc::new(unsafe { OwnedFd::from_raw_fd(fd) }))
}

fn ping(fd: Option<&OwnedFd>) {
    let Some(fd) = fd else {
        return;
    };
    let value: u64 = 1;
    unsafe {
        libc::write(
            fd.as_raw_fd(),
            &value as *const u64 as *const libc::c_void,
            8,
        );
    }
}

fn drain(fd: &OwnedFd) {
    let mut value: u64 = 0;
    unsafe {
        libc::read(
            fd.as_raw_fd(),
            &mut value as *mut u64 as *mut libc::c_void,
            8,
        );
    }
}

enum Command {
    Set {
        path: Option<PathBuf>,
        transition: WallpaperTransition,
        duration: Duration,
    },
}

#[derive(Clone, Copy, Debug)]
struct OutputId(u32);

#[derive(Clone, Copy, Debug)]
struct SurfaceId(u32);

struct OutputState {
    output: wl_output::WlOutput,
    registry_name: u32,
    name: Option<String>,
    scale: i32,
}

struct WallpaperLayer {
    output: OutputId,
    surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    width: u32,
    height: u32,
    scale: i32,
    buffers: Vec<wl_buffer::WlBuffer>,
    configured: bool,
    shown: bool,
    transition: Option<Transition>,
    /// Persistent transparent surface above the base, used only during a
    /// compositor alpha fade. It is created when `wp_alpha_modifier_v1` is
    /// advertised and has no buffer attached while idle.
    overlay: Option<FadeOverlay>,
    compositor_fade: Option<CompositorFade>,
}

struct FadeOverlay {
    surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    modifier: wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1,
    surface_id: u32,
    width: u32,
    height: u32,
    scale: i32,
    buffers: Vec<wl_buffer::WlBuffer>,
    configured: bool,
}

struct CompositorFade {
    started: Instant,
    duration: Duration,
    width: u32,
    height: u32,
}

struct Transition {
    old: Arc<Vec<u8>>,
    new: Arc<Vec<u8>>,
    kind: WallpaperTransition,
    started: Instant,
    duration: Duration,
    width: u32,
    height: u32,
}

struct State {
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1,
    alpha_modifier: Option<wp_alpha_modifier_v1::WpAlphaModifierV1>,
    qh: QueueHandle<State>,
    outputs: HashMap<u32, OutputState>,
    layers: HashMap<u32, WallpaperLayer>,
    next_surface: u32,
    path: Option<PathBuf>,
    transition: WallpaperTransition,
    duration: Duration,
    band_tx: Sender<BarBand>,
    ready: Arc<AtomicBool>,
}

impl State {
    fn create_output(
        &mut self,
        registry: &wl_registry::WlRegistry,
        name: u32,
        version: u32,
    ) -> Result<()> {
        let id = self.outputs.keys().copied().max().unwrap_or(0) + 1;
        let output = registry.bind::<wl_output::WlOutput, _, _>(
            name,
            version.min(4),
            &self.qh,
            OutputId(id),
        );
        self.outputs.insert(
            id,
            OutputState {
                output,
                registry_name: name,
                name: None,
                scale: 1,
            },
        );
        self.create_layer(id)
    }

    fn create_layer_surface(
        &self,
        output: &wl_output::WlOutput,
        scale: i32,
        surface_id: u32,
    ) -> (wl_surface::WlSurface, zwlr_layer_surface_v1::ZwlrLayerSurfaceV1) {
        let surface = self.compositor.create_surface(&self.qh, ());
        let region = self.compositor.create_region(&self.qh, ());
        surface.set_input_region(Some(&region));
        region.destroy();
        surface.set_buffer_scale(scale);
        let layer = self.layer_shell.get_layer_surface(
            &surface,
            Some(output),
            zwlr_layer_shell_v1::Layer::Background,
            WALLPAPER_NAMESPACE.into(),
            &self.qh,
            SurfaceId(surface_id),
        );
        layer.set_anchor(
            zwlr_layer_surface_v1::Anchor::Top
                | zwlr_layer_surface_v1::Anchor::Bottom
                | zwlr_layer_surface_v1::Anchor::Left
                | zwlr_layer_surface_v1::Anchor::Right,
        );
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
        layer.set_size(0, 0);
        surface.commit();
        (surface, layer)
    }

    fn create_layer(&mut self, output_id: u32) -> Result<()> {
        let Some(output) = self.outputs.get(&output_id) else {
            return Ok(());
        };
        let output_proxy = output.output.clone();
        let scale = output.scale.max(1);
        let surface_id = self.next_surface;
        self.next_surface = self.next_surface.wrapping_add(1);
        let (surface, layer) = self.create_layer_surface(&output_proxy, scale, surface_id);
        let overlay = if let Some(manager) = self.alpha_modifier.clone() {
            let overlay_id = self.next_surface;
            self.next_surface = self.next_surface.wrapping_add(1);
            let (overlay_surface, overlay_layer) =
                self.create_layer_surface(&output_proxy, scale, overlay_id);
            let modifier = manager.get_surface(&overlay_surface, &self.qh, ());
            Some(FadeOverlay {
                surface: overlay_surface,
                layer: overlay_layer,
                modifier,
                surface_id: overlay_id,
                width: 0,
                height: 0,
                scale,
                buffers: Vec::new(),
                configured: false,
            })
        } else {
            None
        };
        self.layers.insert(
            surface_id,
            WallpaperLayer {
                output: OutputId(output_id),
                surface,
                layer,
                width: 0,
                height: 0,
                scale,
                buffers: Vec::new(),
                configured: false,
                shown: false,
                transition: None,
                overlay,
                compositor_fade: None,
            },
        );
        Ok(())
    }

    fn apply_set(
        &mut self,
        path: Option<PathBuf>,
        transition: WallpaperTransition,
        duration: Duration,
    ) {
        let old = self.path.clone();
        let changed = old != path;
        self.path = path.clone();
        self.transition = transition;
        self.duration = duration;
        if path.is_none() {
            self.ready.store(true, Ordering::Release);
        }
        if !changed {
            return;
        }
        for id in self.layers.keys().copied().collect::<Vec<_>>() {
            let animated = transition != WallpaperTransition::None && !duration.is_zero();
            match (&old, &path) {
                (Some(old), Some(new)) if old != new && animated => {
                    self.start_transition(id, Some(old), new, transition, duration);
                }
                (None, Some(new)) if animated => {
                    self.start_transition(id, None, new, transition, duration);
                }
                _ => self.redraw_static(id),
            }
        }
    }

    fn start_transition(
        &mut self,
        surface_id: u32,
        old_path: Option<&Path>,
        new_path: &Path,
        kind: WallpaperTransition,
        duration: Duration,
    ) {
        let Some(layer) = self.layers.get(&surface_id) else {
            return;
        };
        if !layer.configured || layer.width == 0 || layer.height == 0 {
            self.redraw_static(surface_id);
            return;
        }
        let output_scale = self
            .outputs
            .get(&surface_id_output(layer.output))
            .map(|output| output.scale)
            .unwrap_or(1)
            .max(1);
        let width = layer.width * output_scale as u32;
        let height = layer.height * output_scale as u32;
        let Some(new) = decode_wallpaper(new_path, width, height) else {
            self.redraw_static(surface_id);
            return;
        };
        let kind = resolved_transition(kind, new.len());
        self.ready.store(false, Ordering::Release);
        self.publish_band(&new, width, height);
        if kind == WallpaperTransition::Fade
            && self.start_compositor_fade(
                surface_id,
                old_path,
                &new,
                width,
                height,
                duration,
            )
        {
            return;
        }
        let old = match old_path {
            Some(path) => match decode_wallpaper(path, width, height) {
                Some(pixels) => pixels,
                None => {
                    self.redraw_static(surface_id);
                    return;
                }
            },
            None => black_pixels(width, height),
        };
        if let Some(layer) = self.layers.get_mut(&surface_id) {
            detach_overlay(layer);
            layer.transition = Some(Transition {
                old: Arc::new(old),
                new: Arc::new(new),
                kind,
                started: Instant::now(),
                duration,
                width,
                height,
            });
        }
        self.render_transition(surface_id);
    }

    fn start_compositor_fade(
        &mut self,
        surface_id: u32,
        old_path: Option<&Path>,
        new: &[u8],
        width: u32,
        height: u32,
        duration: Duration,
    ) -> bool {
        let Some(layer) = self.layers.get(&surface_id) else {
            return false;
        };
        let Some(overlay) = layer.overlay.as_ref() else {
            return false;
        };
        if !overlay.configured || overlay.width == 0 || overlay.height == 0 {
            return false;
        }
        let old_pixels = match old_path {
            Some(path) => match decode_wallpaper(path, width, height) {
                Some(pixels) => pixels,
                None => return false,
            },
            None => black_pixels(width, height),
        };
        let output_scale = self
            .outputs
            .get(&surface_id_output(layer.output))
            .map(|output| output.scale)
            .unwrap_or(1)
            .max(1);
        let overlay_id = overlay.surface_id;
        let Some(old_buffer) =
            self.create_shm_buffer(overlay_id, width, height, &old_pixels)
        else {
            return false;
        };
        let Some(new_buffer) =
            self.create_shm_buffer(surface_id, width, height, new)
        else {
            old_buffer.destroy();
            return false;
        };
        let Some(layer) = self.layers.get_mut(&surface_id) else {
            old_buffer.destroy();
            new_buffer.destroy();
            return false;
        };
        if let Some(overlay) = layer.overlay.as_mut() {
            if overlay.scale != output_scale {
                overlay.scale = output_scale;
                overlay.surface.set_buffer_scale(output_scale);
            }
            overlay.surface.attach(Some(&old_buffer), 0, 0);
            overlay
                .surface
                .damage_buffer(0, 0, width as i32, height as i32);
            overlay.modifier.set_multiplier(u32::MAX);
            overlay.surface.commit();
            overlay.buffers.push(old_buffer);
        }
        if layer.scale != output_scale {
            layer.scale = output_scale;
            layer.surface.set_buffer_scale(output_scale);
        }
        layer.surface.attach(Some(&new_buffer), 0, 0);
        layer
            .surface
            .damage_buffer(0, 0, width as i32, height as i32);
        layer.surface.commit();
        layer.buffers.push(new_buffer);
        layer.shown = true;
        layer.transition = None;
        layer.compositor_fade = Some(CompositorFade {
            started: Instant::now(),
            duration,
            width,
            height,
        });
        true
    }

    fn advance_transitions(&mut self) {
        let ids = self
            .layers
            .iter()
            .filter_map(|(id, layer)| {
                (layer.transition.is_some() || layer.compositor_fade.is_some())
                    .then_some(*id)
            })
            .collect::<Vec<_>>();
        for id in ids {
            if self
                .layers
                .get(&id)
                .is_some_and(|layer| layer.compositor_fade.is_some())
            {
                self.render_compositor_fade(id);
            } else {
                self.render_transition(id);
            }
        }
    }

    fn render_compositor_fade(&mut self, surface_id: u32) {
        let Some(layer) = self.layers.get(&surface_id) else {
            return;
        };
        let Some(fade) = layer.compositor_fade.as_ref() else {
            return;
        };
        let progress = (fade.started.elapsed().as_secs_f32()
            / fade.duration.as_secs_f32().max(0.001))
        .clamp(0., 1.);
        let width = fade.width;
        let height = fade.height;
        let done = progress >= 1.;
        let mut finished = false;
        if let Some(layer) = self.layers.get_mut(&surface_id) {
            if let Some(overlay) = layer.overlay.as_mut() {
                if done {
                    overlay.surface.attach(None, 0, 0);
                    overlay.surface.commit();
                } else {
                    overlay
                        .modifier
                        .set_multiplier(fade_multiplier(progress));
                    overlay
                        .surface
                        .damage_buffer(0, 0, width as i32, height as i32);
                    overlay.surface.commit();
                }
            }
            if done {
                layer.compositor_fade = None;
                finished = true;
            }
        }
        if finished {
            self.update_ready();
            trim_allocator();
        }
    }

    fn render_transition(&mut self, surface_id: u32) {
        let Some(layer) = self.layers.get(&surface_id) else {
            return;
        };
        let Some(transition) = &layer.transition else {
            return;
        };
        let progress = (transition.started.elapsed().as_secs_f32()
            / transition.duration.as_secs_f32().max(0.001))
        .clamp(0., 1.);
        let pixels = compose_frame(
            &transition.old,
            &transition.new,
            transition.kind,
            progress,
            transition.width,
            transition.height,
        );
        let width = transition.width;
        let height = transition.height;
        let done = progress >= 1.;
        self.attach_pixels(surface_id, width, height, &pixels);
        drop(pixels);
        if done {
            if let Some(layer) = self.layers.get_mut(&surface_id) {
                layer.transition = None;
            }
            self.update_ready();
            trim_allocator();
        }
    }

    fn redraw(&mut self, surface_id: u32) {
        let initial = self.path.is_some()
            && self.transition != WallpaperTransition::None
            && !self.duration.is_zero()
            && self.layers.get(&surface_id).is_some_and(|layer| {
                !layer.shown
                    && layer.transition.is_none()
                    && layer.compositor_fade.is_none()
            });
        if let Some(layer) = self.layers.get(&surface_id) {
            if layer.compositor_fade.is_some() {
                self.render_compositor_fade(surface_id);
                return;
            }
            if layer.transition.is_some() {
                self.render_transition(surface_id);
                return;
            }
        }
        if initial {
            let path = self.path.clone().unwrap();
            self.start_transition(surface_id, None, &path, self.transition, self.duration);
            if self.layers.get(&surface_id).is_some_and(|layer| {
                layer.transition.is_some() || layer.compositor_fade.is_some()
            }) {
                return;
            }
        }
        self.redraw_static(surface_id);
    }

    fn redraw_static(&mut self, surface_id: u32) {
        if let Some(layer) = self.layers.get_mut(&surface_id) {
            layer.transition = None;
            detach_overlay(layer);
        }
        let Some(path) = self.path.clone() else {
            let Some(layer) = self.layers.get_mut(&surface_id) else {
                return;
            };
            layer.surface.attach(None, 0, 0);
            layer.surface.commit();
            return;
        };
        let Some(layer) = self.layers.get(&surface_id) else {
            return;
        };
        if !layer.configured || layer.width == 0 || layer.height == 0 {
            return;
        }
        let output_scale = self
            .outputs
            .get(&surface_id_output(layer.output))
            .map(|output| output.scale)
            .unwrap_or(1);
        let width = layer.width * output_scale.max(1) as u32;
        let height = layer.height * output_scale.max(1) as u32;
        let Some(pixels) = decode_wallpaper(&path, width, height) else {
            self.ready.store(true, Ordering::Release);
            return;
        };
        self.publish_band(&pixels, width, height);
        if let Some(layer) = self.layers.get_mut(&surface_id) {
            if output_scale != layer.scale {
                layer.scale = output_scale;
                layer.surface.set_buffer_scale(output_scale);
            }
            if let Some(overlay) = layer.overlay.as_mut() {
                if overlay.scale != output_scale {
                    overlay.scale = output_scale;
                    overlay.surface.set_buffer_scale(output_scale);
                }
            }
        }
        self.attach_pixels(surface_id, width, height, &pixels);
        self.update_ready();
        drop(pixels);
        trim_allocator();
    }

    fn update_ready(&self) {
        let ready = self.layers.values().all(|layer| {
            layer.shown && layer.transition.is_none() && layer.compositor_fade.is_none()
        });
        self.ready.store(ready, Ordering::Release);
    }

    fn publish_band(&self, pixels: &[u8], width: u32, height: u32) {
        if let Some(band) = wallpaper_band(pixels, width, height) {
            let _ = self.band_tx.try_send(band);
        }
    }

    fn create_shm_buffer(
        &self,
        surface_id: u32,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Option<wl_buffer::WlBuffer> {
        let stride = width as i32 * 4;
        let size = stride as usize * height as usize;
        let mut file = tempfile::tempfile().ok()?;
        file.write_all(pixels).ok()?;
        let pool = self
            .shm
            .create_pool(file.as_fd(), size as i32, &self.qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride,
            wl_shm::Format::Argb8888,
            &self.qh,
            SurfaceId(surface_id),
        );
        pool.destroy();
        Some(buffer)
    }

    fn attach_pixels(&mut self, surface_id: u32, width: u32, height: u32, pixels: &[u8]) {
        let Some(buffer) = self.create_shm_buffer(surface_id, width, height, pixels) else {
            return;
        };
        let Some(layer) = self.layers.get_mut(&surface_id) else {
            buffer.destroy();
            return;
        };
        layer.surface.attach(Some(&buffer), 0, 0);
        layer
            .surface
            .damage_buffer(0, 0, width as i32, height as i32);
        layer.surface.commit();
        layer.buffers.push(buffer);
        layer.shown = true;
    }
}

fn detach_overlay(layer: &mut WallpaperLayer) {
    let active = layer.compositor_fade.take().is_some()
        || layer
            .overlay
            .as_ref()
            .is_some_and(|overlay| !overlay.buffers.is_empty());
    if active {
        if let Some(overlay) = layer.overlay.as_mut() {
            overlay.surface.attach(None, 0, 0);
            overlay.surface.commit();
        }
    }
}

fn destroy_layer(mut layer: WallpaperLayer) {
    layer.layer.destroy();
    layer.surface.destroy();
    for buffer in layer.buffers.drain(..) {
        buffer.destroy();
    }
    if let Some(mut overlay) = layer.overlay.take() {
        overlay.modifier.destroy();
        overlay.layer.destroy();
        overlay.surface.destroy();
        for buffer in overlay.buffers.drain(..) {
            buffer.destroy();
        }
    }
}

fn resolved_transition(kind: WallpaperTransition, new_len: usize) -> WallpaperTransition {
    if kind == WallpaperTransition::Random {
        match (new_len >> 8) % 4 {
            0 => WallpaperTransition::Fade,
            1 => WallpaperTransition::Left,
            2 => WallpaperTransition::Right,
            _ => WallpaperTransition::Top,
        }
    } else {
        kind
    }
}

/// Alpha multiplier for a crossfade progress: opaque old at 0, transparent at 1.
fn fade_multiplier(progress: f32) -> u32 {
    ((1.0 - progress.clamp(0., 1.)) as f64 * f64::from(u32::MAX)).round() as u32
}

fn surface_id_output(id: OutputId) -> u32 {
    id.0
}

fn decode_wallpaper(path: &Path, width: u32, height: u32) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    let reader = ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let (source_width, source_height) = reader.into_dimensions().ok()?;
    if u64::from(source_width) * u64::from(source_height) > MAX_WALLPAPER_PIXELS {
        return None;
    }
    let image = image::load_from_memory(&bytes).ok()?;
    let mut image = DynamicImage::ImageRgba8(image.into_rgba8());
    image = DynamicImage::ImageRgba8(
        image
            .resize_to_fill(width, height, FilterType::Lanczos3)
            .into_rgba8(),
    );
    let mut pixels = image.into_rgba8().into_raw();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Some(pixels)
}

fn trim_allocator() {
    crate::allocator::trim_idle();
}

fn wallpaper_band(pixels: &[u8], width: u32, height: u32) -> Option<BarBand> {
    if width == 0 || height == 0 {
        return None;
    }
    let rows = ((height as f32 * 0.06).round() as u32).max(1).min(height);
    let step = (width / 96).max(1);
    let mut sums = [0u64; 3];
    let mut count = 0u64;
    for y in 0..rows {
        for x in (0..width).step_by(step as usize) {
            let index = ((y * width + x) * 4) as usize;
            if index + 3 >= pixels.len() {
                continue;
            }
            sums[0] += u64::from(pixels[index + 2]);
            sums[1] += u64::from(pixels[index + 1]);
            sums[2] += u64::from(pixels[index]);
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    let rgb = sums.map(|sum| (sum / count) as u8);
    Some(BarBand {
        rgb,
        luminance: relative_luminance(rgb),
    })
}

fn black_pixels(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = vec![0; width as usize * height as usize * 4];
    for pixel in pixels.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    pixels
}

fn compose_frame(
    old: &[u8],
    new: &[u8],
    kind: WallpaperTransition,
    progress: f32,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let progress = progress.clamp(0., 1.);
    let mut out = old.to_vec();
    let kind = resolved_transition(kind, new.len());
    match kind {
        WallpaperTransition::None => out.copy_from_slice(new),
        WallpaperTransition::Fade => {
            let opacity = (progress * 255.) as i32;
            for (old, new) in out.iter_mut().zip(new.iter()) {
                *old =
                    ((i32::from(*old) * (255 - opacity) + i32::from(*new) * opacity) / 255) as u8;
            }
        }
        WallpaperTransition::Left | WallpaperTransition::Wipe => {
            let reveal = (width as f32 * progress) as usize;
            for y in 0..height as usize {
                let start = y * width as usize * 4;
                let end = start + reveal * 4;
                out[start..end].copy_from_slice(&new[start..end]);
            }
        }
        WallpaperTransition::Right => {
            let reveal = (width as f32 * progress) as usize;
            for y in 0..height as usize {
                let start = y * width as usize * 4;
                let end = start + width as usize * 4;
                let begin = end - reveal * 4;
                out[begin..end].copy_from_slice(&new[begin..end]);
            }
        }
        WallpaperTransition::Top => {
            let reveal = (height as f32 * progress) as usize;
            let end = reveal * width as usize * 4;
            out[..end].copy_from_slice(&new[..end]);
        }
        WallpaperTransition::Bottom => {
            let reveal = (height as f32 * progress) as usize;
            let begin = (height as usize - reveal) * width as usize * 4;
            out[begin..].copy_from_slice(&new[begin..]);
        }
        WallpaperTransition::Grow => {
            if progress >= 1. {
                out.copy_from_slice(new);
            } else {
                let target_width = (width as f32 * progress).max(1.) as u32;
                let target_height = (height as f32 * progress).max(1.) as u32;
                let Some(source) = image::RgbaImage::from_raw(width, height, new.to_vec()) else {
                    return out;
                };
                let resized = image::imageops::resize(
                    &source,
                    target_width,
                    target_height,
                    FilterType::Triangle,
                );
                let left = (width - target_width) / 2;
                let top = (height - target_height) / 2;
                for y in 0..target_height {
                    let dst = ((top + y) * width + left) as usize * 4;
                    let src = (y * target_width) as usize * 4;
                    out[dst..dst + target_width as usize * 4]
                        .copy_from_slice(&resized.as_raw()[src..src + target_width as usize * 4]);
                }
            }
        }
        WallpaperTransition::Random => unreachable!(),
    }
    out
}

fn run(
    _environment: HashMap<String, String>,
    commands: Receiver<Command>,
    band_tx: Sender<BarBand>,
    ready: Arc<AtomicBool>,
    wake: Option<Arc<OwnedFd>>,
) -> Result<()> {
    let connection = Connection::connect_to_env().context("连接 Wayland 失败")?;
    let (globals, mut event_queue) =
        registry_queue_init::<State>(&connection).context("读取 Wayland globals 失败")?;
    let qh = event_queue.handle();
    let compositor = globals
        .bind::<wl_compositor::WlCompositor, _, _>(&qh, 4..=6, ())
        .context("缺少 wl_compositor")?;
    let shm = globals
        .bind::<wl_shm::WlShm, _, _>(&qh, 1..=1, ())
        .context("缺少 wl_shm")?;
    let layer_shell = globals
        .bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, _, _>(&qh, 1..=4, ())
        .context("缺少 wlr-layer-shell")?;
    let alpha_modifier = globals
        .bind::<wp_alpha_modifier_v1::WpAlphaModifierV1, _, _>(&qh, 1..=1, ())
        .ok();
    let mut state = State {
        compositor,
        shm,
        layer_shell,
        alpha_modifier,
        qh,
        outputs: HashMap::new(),
        layers: HashMap::new(),
        next_surface: 1,
        path: None,
        transition: WallpaperTransition::None,
        duration: Duration::ZERO,
        band_tx,
        ready,
    };
    let names = globals.contents().clone_list();
    for global in names {
        if global.interface == "wl_output" {
            state.create_output(globals.registry(), global.name, global.version)?;
        }
    }
    event_queue.roundtrip(&mut state)?;

    loop {
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Set {
                    path,
                    transition,
                    duration,
                } => state.apply_set(path, transition, duration),
            }
        }
        state.advance_transitions();
        if commands.is_closed() {
            break;
        }
        event_queue.flush().context("刷新壁纸 Wayland 连接失败")?;
        event_queue
            .dispatch_pending(&mut state)
            .context("分发壁纸 Wayland 事件失败")?;
        let guard = event_queue.prepare_read();
        let fd = guard
            .as_ref()
            .map(|guard| guard.connection_fd().as_raw_fd());
        let Some(fd) = fd else {
            continue;
        };
        // A running transition needs its 25 ms frame cadence; otherwise the
        // thread sleeps until Wayland or a wallpaper command wakes it.
        let animating = state.layers.values().any(|layer| {
            layer.transition.is_some() || layer.compositor_fade.is_some()
        });
        let timeout = if wake.is_some() && !animating { -1 } else { 25 };
        let mut pollfds = [
            libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake.as_ref().map_or(-1, |wake| wake.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let count = if wake.is_some() { 2 } else { 1 };
        let result = unsafe { libc::poll(pollfds.as_mut_ptr(), count, timeout) };
        if result < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if pollfds[0].revents & libc::POLLIN != 0 {
            if let Some(guard) = guard {
                guard.read().context("读取壁纸 Wayland 事件失败")?;
            }
            event_queue
                .dispatch_pending(&mut state)
                .context("分发壁纸 Wayland 事件失败")?;
        }
        if count == 2 && pollfds[1].revents & libc::POLLIN != 0 {
            if let Some(wake) = wake.as_deref() {
                drain(wake);
            }
        }
    }
    Ok(())
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == "wl_output" => {
                let _ = state.create_output(registry, name, version);
            }
            wl_registry::Event::GlobalRemove { name } => {
                let output = state
                    .outputs
                    .iter()
                    .find_map(|(id, output)| (output.registry_name == name).then_some(*id));
                let Some(output) = output else {
                    return;
                };
                let layers = state
                    .layers
                    .iter()
                    .filter_map(|(id, layer)| (layer.output.0 == output).then_some(*id))
                    .collect::<Vec<_>>();
                for layer in layers {
                    if let Some(surface) = state.layers.remove(&layer) {
                        destroy_layer(surface);
                    }
                }
                state.outputs.remove(&output);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, OutputId> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        id: &OutputId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(output) = state.outputs.get_mut(&id.0) {
            match event {
                wl_output::Event::Name { name } => output.name = Some(name),
                wl_output::Event::Scale { factor } => {
                    output.scale = factor.max(1);
                    let surfaces = state
                        .layers
                        .iter()
                        .filter_map(|(id, layer)| (layer.output.0 == *id).then_some(*id))
                        .collect::<Vec<_>>();
                    for surface in surfaces {
                        state.redraw(surface);
                    }
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, SurfaceId> for State {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        id: &SurfaceId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                let is_base = state.layers.contains_key(&id.0);
                if let Some(surface) = state.layers.get_mut(&id.0) {
                    surface.width = width;
                    surface.height = height;
                    surface.configured = true;
                } else {
                    for surface in state.layers.values_mut() {
                        if let Some(overlay) = surface.overlay.as_mut() {
                            if overlay.surface_id == id.0 {
                                overlay.width = width;
                                overlay.height = height;
                                overlay.configured = true;
                                break;
                            }
                        }
                    }
                }
                if is_base {
                    state.redraw(id.0);
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                if let Some(surface) = state.layers.remove(&id.0) {
                    destroy_layer(surface);
                } else {
                    let mut finished = false;
                    for surface in state.layers.values_mut() {
                        if surface
                            .overlay
                            .as_ref()
                            .is_some_and(|overlay| overlay.surface_id == id.0)
                        {
                            if let Some(mut overlay) = surface.overlay.take() {
                                overlay.modifier.destroy();
                                overlay.layer.destroy();
                                overlay.surface.destroy();
                                for buffer in overlay.buffers.drain(..) {
                                    buffer.destroy();
                                }
                            }
                            surface.compositor_fade = None;
                            finished = true;
                            break;
                        }
                    }
                    if finished {
                        state.update_ready();
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, SurfaceId> for State {
    fn event(
        state: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        id: &SurfaceId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            buffer.destroy();
            if let Some(surface) = state.layers.get_mut(&id.0) {
                surface.buffers.retain(|candidate| candidate != buffer);
            } else {
                for surface in state.layers.values_mut() {
                    if let Some(overlay) = surface.overlay.as_mut() {
                        if overlay.surface_id == id.0 {
                            overlay.buffers.retain(|candidate| candidate != buffer);
                            break;
                        }
                    }
                }
            }
        }
    }
}

wayland_client::delegate_noop!(State: ignore wl_compositor::WlCompositor);
wayland_client::delegate_noop!(State: ignore wl_shm::WlShm);
wayland_client::delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
wayland_client::delegate_noop!(State: ignore wl_surface::WlSurface);
wayland_client::delegate_noop!(State: ignore wl_region::WlRegion);
wayland_client::delegate_noop!(State: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);
wayland_client::delegate_noop!(State: ignore wp_alpha_modifier_v1::WpAlphaModifierV1);
wayland_client::delegate_noop!(State: ignore wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_multiplier_spans_opaque_to_transparent() {
        assert_eq!(fade_multiplier(0.), u32::MAX);
        assert_eq!(fade_multiplier(1.), 0);
        assert_eq!(fade_multiplier(0.5), u32::MAX / 2 + 1);
        assert_eq!(fade_multiplier(-1.), u32::MAX);
        assert_eq!(fade_multiplier(2.), 0);
    }

    #[test]
    fn random_transition_resolves_from_the_new_frame_length() {
        assert_eq!(
            resolved_transition(WallpaperTransition::Random, 0),
            WallpaperTransition::Fade
        );
        assert_eq!(
            resolved_transition(WallpaperTransition::Random, 1 << 8),
            WallpaperTransition::Left
        );
        assert_eq!(
            resolved_transition(WallpaperTransition::Fade, 1 << 10),
            WallpaperTransition::Fade
        );
    }

    #[test]
    fn a_queued_command_wakes_a_poll_with_no_timeout() {
        let wake = event_fd().expect("Linux provides eventfd");
        let read = wake.clone();
        let waiter = std::thread::spawn(move || {
            let mut pollfds = [libc::pollfd {
                fd: read.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            // The idle wallpaper loop polls with -1; a wallpaper change must
            // still wake it through the eventfd.
            let result = unsafe { libc::poll(pollfds.as_mut_ptr(), 1, 5_000) };
            assert_eq!(result, 1, "the eventfd wakes the idle poll");
            drain(&read);
            pollfds[0].revents & libc::POLLIN != 0
        });
        std::thread::sleep(Duration::from_millis(20));
        ping(Some(&wake));
        assert!(waiter.join().unwrap());
    }
}
