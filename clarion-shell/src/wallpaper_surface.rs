// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    collections::HashMap,
    io::Write,
    os::fd::{AsFd, AsRawFd},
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
        let thread = std::thread::Builder::new()
            .name("clarion-wallpaper".into())
            .spawn(move || {
                if let Err(error) = run(environment, rx, band_tx, thread_ready.clone()) {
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
        Some(Self { tx, bands, ready })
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
    }

    pub(crate) fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub(crate) fn take_band(&self) -> Option<BarBand> {
        self.bands.try_recv().ok()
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

    fn create_layer(&mut self, output_id: u32) -> Result<()> {
        let Some(output) = self.outputs.get(&output_id) else {
            return Ok(());
        };
        let surface_id = self.next_surface;
        self.next_surface = self.next_surface.wrapping_add(1);
        let surface = self.compositor.create_surface(&self.qh, ());
        let region = self.compositor.create_region(&self.qh, ());
        surface.set_input_region(Some(&region));
        region.destroy();
        surface.set_buffer_scale(output.scale.max(1));
        let layer = self.layer_shell.get_layer_surface(
            &surface,
            Some(&output.output),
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
        self.layers.insert(
            surface_id,
            WallpaperLayer {
                output: OutputId(output_id),
                surface,
                layer,
                width: 0,
                height: 0,
                scale: output.scale,
                buffers: Vec::new(),
                configured: false,
                shown: false,
                transition: None,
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
        let Some(new) = decode_wallpaper(new_path, width, height) else {
            self.redraw_static(surface_id);
            return;
        };
        self.ready.store(false, Ordering::Release);
        self.publish_band(&new, width, height);
        if let Some(layer) = self.layers.get_mut(&surface_id) {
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

    fn advance_transitions(&mut self) {
        let ids = self
            .layers
            .iter()
            .filter_map(|(id, layer)| layer.transition.is_some().then_some(*id))
            .collect::<Vec<_>>();
        for id in ids {
            self.render_transition(id);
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
            && self
                .layers
                .get(&surface_id)
                .is_some_and(|layer| !layer.shown && layer.transition.is_none());
        if let Some(layer) = self.layers.get(&surface_id) {
            if layer.transition.is_some() {
                self.render_transition(surface_id);
                return;
            }
        }
        if initial {
            let path = self.path.clone().unwrap();
            self.start_transition(surface_id, None, &path, self.transition, self.duration);
            if self
                .layers
                .get(&surface_id)
                .is_some_and(|layer| layer.transition.is_some())
            {
                return;
            }
        }
        self.redraw_static(surface_id);
    }

    fn redraw_static(&mut self, surface_id: u32) {
        let Some(path) = self.path.clone() else {
            let Some(layer) = self.layers.get_mut(&surface_id) else {
                return;
            };
            layer.surface.attach(None, 0, 0);
            layer.surface.commit();
            return;
        };
        let Some(layer) = self.layers.get_mut(&surface_id) else {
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
        if output_scale != layer.scale {
            layer.scale = output_scale;
            layer.surface.set_buffer_scale(output_scale);
        }
        let width = layer.width * output_scale.max(1) as u32;
        let height = layer.height * output_scale.max(1) as u32;
        let Some(pixels) = decode_wallpaper(&path, width, height) else {
            self.ready.store(true, Ordering::Release);
            return;
        };
        self.publish_band(&pixels, width, height);
        self.attach_pixels(surface_id, width, height, &pixels);
        self.update_ready();
        drop(pixels);
        trim_allocator();
    }

    fn update_ready(&self) {
        let ready = self
            .layers
            .values()
            .all(|layer| layer.shown && layer.transition.is_none());
        self.ready.store(ready, Ordering::Release);
    }

    fn publish_band(&self, pixels: &[u8], width: u32, height: u32) {
        if let Some(band) = wallpaper_band(pixels, width, height) {
            let _ = self.band_tx.try_send(band);
        }
    }

    fn attach_pixels(&mut self, surface_id: u32, width: u32, height: u32, pixels: &[u8]) {
        let stride = width as i32 * 4;
        let size = stride as usize * height as usize;
        let Ok(mut file) = tempfile::tempfile() else {
            return;
        };
        if file.write_all(pixels).is_err() {
            return;
        }
        let Some(layer) = self.layers.get_mut(&surface_id) else {
            return;
        };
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
        layer.surface.attach(Some(&buffer), 0, 0);
        layer
            .surface
            .damage_buffer(0, 0, width as i32, height as i32);
        layer.surface.commit();
        layer.buffers.push(buffer);
        layer.shown = true;
    }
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
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
    }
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
    let kind = if kind == WallpaperTransition::Random {
        match (new.len() >> 8) % 4 {
            0 => WallpaperTransition::Fade,
            1 => WallpaperTransition::Left,
            2 => WallpaperTransition::Right,
            _ => WallpaperTransition::Top,
        }
    } else {
        kind
    };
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
    let mut state = State {
        compositor,
        shm,
        layer_shell,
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
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let result = unsafe { libc::poll(&mut pollfd, 1, 25) };
        if result < 0 {
            break;
        }
        if pollfd.revents & libc::POLLIN != 0 {
            if let Some(guard) = guard {
                guard.read().context("读取壁纸 Wayland 事件失败")?;
            }
            event_queue
                .dispatch_pending(&mut state)
                .context("分发壁纸 Wayland 事件失败")?;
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
                        surface.layer.destroy();
                        surface.surface.destroy();
                        for buffer in surface.buffers {
                            buffer.destroy();
                        }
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
                if let Some(surface) = state.layers.get_mut(&id.0) {
                    surface.width = width;
                    surface.height = height;
                    surface.configured = true;
                }
                state.redraw(id.0);
            }
            zwlr_layer_surface_v1::Event::Closed => {
                if let Some(surface) = state.layers.remove(&id.0) {
                    surface.layer.destroy();
                    surface.surface.destroy();
                    for buffer in surface.buffers {
                        buffer.destroy();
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
