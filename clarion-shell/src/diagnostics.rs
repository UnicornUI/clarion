//! Shell-side frame and memory diagnostics.
//!
//! Frames are sampled from each surface's `render`, so the numbers describe
//! the shell itself (view-tree build cost and the interval between frames of
//! one surface), not the compositor. Memory is read on demand from
//! `/proc/self/smaps_rollup` and the process's DRM fdinfo files, so a query
//! never allocates a sampler thread or changes what the shell is drawing.
//!
//! The recording path costs two `Instant::now()` calls and one short mutex
//! hold per frame.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Frames kept in the ring (about 1.7 s at 144 Hz, longer when idle).
pub const CAPACITY: usize = 240;
/// Surface start times remembered before the idle ones are forgotten.
pub const LAST_STARTS: usize = 64;
/// A gap longer than this between two frames of one surface is idle time,
/// not a slow frame.
const CONTINUOUS: Duration = Duration::from_millis(100);
/// Only frames this recent describe a live cadence (fps, jank).
const ANIMATING_WITHIN_MS: f64 = 250.0;
/// Window for the per-view redraw count in the `views` report.
const VIEW_WINDOW_MS: f64 = 1000.0;
/// An animation frame later than this multiple of the median is janky.
const JANK_FACTOR: f64 = 1.5;
/// Guards the fps division when the median interval rounds to zero.
const MIN_INTERVAL_MS: f64 = 0.1;
/// Newest frames included verbatim in the report.
const REPORT_FRAMES: usize = 32;
const MS_PER_S: f64 = 1000.0;

/// Stable identity of one (surface, output) pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key(u64);

/// FNV-1a over the surface label and output name, so the same surface on two
/// outputs is two series and a rename starts a new one.
pub fn key(label: &str, output: &str) -> Key {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in label.bytes().chain([0]).chain(output.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Key(hash)
}

/// One shell surface's size in physical pixels, registered each render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceSize {
    pub label: &'static str,
    pub output: String,
    pub width: u32,
    pub height: u32,
}

static SURFACES: Mutex<Option<HashMap<Key, SurfaceSize>>> = Mutex::new(None);

/// Records (or refreshes) a surface's physical size. `estimated_swapchain`
/// assumes four RGBA images, the count Mesa's Wayland WSI normally requires.
pub fn surface(key: Key, label: &'static str, output: &str, width: u32, height: u32) {
    let mut guard = SURFACES.lock().unwrap_or_else(|error| error.into_inner());
    let surfaces = guard.get_or_insert_with(HashMap::new);
    surfaces.insert(
        key,
        SurfaceSize {
            label,
            output: output.to_owned(),
            width,
            height,
        },
    );
}

/// Drops one surface from both the size registry and the frame ring.
pub fn forget_surface(label: &str, output: &str) {
    let key = key(label, output);
    if let Ok(mut guard) = SURFACES.lock() {
        if let Some(surfaces) = guard.as_mut() {
            surfaces.remove(&key);
        }
    }
    with_ring(|ring| ring.forget(key));
}

/// Drops every surface registered for an output (output removed).
pub fn forget_output(output: &str) {
    if let Ok(mut guard) = SURFACES.lock() {
        if let Some(surfaces) = guard.as_mut() {
            surfaces.retain(|_, surface| surface.output != output);
        }
    }
    with_ring(|ring| ring.retain_output(output));
}

fn surfaces_snapshot() -> Vec<SurfaceSize> {
    let guard = SURFACES.lock().unwrap_or_else(|error| error.into_inner());
    let mut surfaces: Vec<_> = guard
        .as_ref()
        .map(|surfaces| surfaces.values().cloned().collect())
        .unwrap_or_default();
    surfaces.sort_by(|a, b| (a.label, &a.output).cmp(&(b.label, &b.output)));
    surfaces
}

/// Estimated bytes of one surface's swapchain: `images * width * height * 4`.
pub fn estimated_swapchain_bytes(surface: &SurfaceSize) -> u64 {
    u64::from(surface.width) * u64::from(surface.height) * 4 * 4
}

#[derive(Debug)]
struct WakeCount {
    count: u64,
    first: Instant,
}

static SERVICE_WAKES: Mutex<Option<HashMap<&'static str, WakeCount>>> = Mutex::new(None);

/// Counts one iteration of a service actor's wake loop. `memory` reports the
/// per-name rate, which is how an accidental poll loop shows up as an actor
/// waking hundreds of times a second while the shell is idle.
pub fn service_wake(name: &'static str) {
    let mut guard = SERVICE_WAKES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let wakes = guard.get_or_insert_with(HashMap::new);
    let entry = wakes.entry(name).or_insert_with(|| WakeCount {
        count: 0,
        first: Instant::now(),
    });
    entry.count += 1;
}

fn service_wakes_snapshot(now: Instant) -> Value {
    let guard = SERVICE_WAKES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut rows: Vec<Value> = guard
        .as_ref()
        .map(|wakes| {
            wakes
                .iter()
                .map(|(name, wake)| {
                    let age = now.saturating_duration_since(wake.first).as_secs_f64();
                    json!({
                        "name": name,
                        "count": wake.count,
                        "age_ms": age * MS_PER_S,
                        "per_s": wake.count as f64 / age.max(0.001),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by(|a, b| {
        let rate = |row: &Value| row["per_s"].as_f64().unwrap_or(0.);
        rate(b).total_cmp(&rate(a))
    });
    Value::Array(rows)
}

#[derive(Debug)]
struct Sample {
    key: Key,
    at: Instant,
    build: Duration,
    interval: Option<Duration>,
}

#[derive(Debug)]
struct SurfaceMeta {
    label: &'static str,
    output: String,
    frames: u64,
    last_at: Option<Instant>,
    last_build: Duration,
    last_interval: Option<Duration>,
}

/// The process-wide sample store, kept separable from the global so tests can
/// drive it with their own clock.
pub(crate) struct Ring {
    capacity: usize,
    samples: VecDeque<Sample>,
    last_start: HashMap<Key, Instant>,
    surfaces: HashMap<Key, SurfaceMeta>,
    total: u64,
}

impl Ring {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            samples: VecDeque::with_capacity(capacity.max(1)),
            last_start: HashMap::new(),
            surfaces: HashMap::new(),
            total: 0,
        }
    }

    /// Records the surface's display names the first time it is seen; later
    /// frames only touch the hash map.
    pub(crate) fn ensure_surface(&mut self, key: Key, label: &'static str, output: &str) {
        self.surfaces.entry(key).or_insert_with(|| SurfaceMeta {
            label,
            output: output.to_owned(),
            frames: 0,
            last_at: None,
            last_build: Duration::ZERO,
            last_interval: None,
        });
    }

    /// Records one finished render. `start` is when the view tree began
    /// building, so the same value anchors both the interval and the age.
    pub(crate) fn record(&mut self, key: Key, start: Instant, build: Duration) {
        let interval = self
            .last_start
            .insert(key, start)
            .map(|previous| start.saturating_duration_since(previous))
            .filter(|gap| *gap <= CONTINUOUS);
        self.samples.push_back(Sample {
            key,
            at: start,
            build,
            interval,
        });
        self.total += 1;
        while self.samples.len() > self.capacity {
            self.samples.pop_front();
        }
        if let Some(surface) = self.surfaces.get_mut(&key) {
            surface.frames += 1;
            surface.last_at = Some(start);
            surface.last_build = build;
            surface.last_interval = interval;
        }
        if self.last_start.len() > LAST_STARTS {
            self.last_start
                .retain(|_, at| start.saturating_duration_since(*at) <= CONTINUOUS);
        }
    }

    /// Drops every surface whose output was removed.
    pub(crate) fn retain_output(&mut self, output: &str) {
        let removed: Vec<Key> = self
            .surfaces
            .iter()
            .filter(|(_, surface)| surface.output == output)
            .map(|(key, _)| *key)
            .collect();
        for key in removed {
            self.forget(key);
        }
    }

    /// Drops one surface's history and summary (window closed).
    pub(crate) fn forget(&mut self, key: Key) {
        self.last_start.remove(&key);
        self.surfaces.remove(&key);
        self.samples.retain(|sample| sample.key != key);
    }

    pub(crate) fn report(&self, now: Instant) -> Value {
        let frames: Vec<(Key, f64, f64, Option<f64>)> = self
            .samples
            .iter()
            .map(|sample| {
                (
                    sample.key,
                    now.saturating_duration_since(sample.at).as_secs_f64() * MS_PER_S,
                    sample.build.as_secs_f64() * MS_PER_S,
                    sample.interval.map(|gap| gap.as_secs_f64() * MS_PER_S),
                )
            })
            .collect();
        let build: Vec<f64> = frames.iter().map(|(_, _, build, _)| *build).collect();
        let intervals: Vec<f64> = frames
            .iter()
            .filter(|(_, age, _, _)| *age <= ANIMATING_WITHIN_MS)
            .filter_map(|(_, _, _, interval)| *interval)
            .collect();
        let interval_stats = stats(&intervals);
        let median = percentiles(&intervals).map(|(p50, ..)| p50.max(MIN_INTERVAL_MS));
        let fps = median.map(|p50| MS_PER_S / p50);
        let janky = median
            .map(|p50| {
                intervals
                    .iter()
                    .filter(|interval| **interval > p50 * JANK_FACTOR)
                    .count()
            })
            .unwrap_or(0);

        let meta = |key: Key| self.surfaces.get(&key);
        let recent: Vec<Value> = frames
            .iter()
            .rev()
            .take(REPORT_FRAMES)
            .rev()
            .map(|(key, age, build, interval)| {
                let name = meta(*key);
                json!({
                    "surface": name.map(|m| m.label).unwrap_or("?"),
                    "output": name.map(|m| m.output.as_str()).unwrap_or(""),
                    "age_ms": age,
                    "build_ms": build,
                    "interval_ms": interval,
                })
            })
            .collect();

        let mut surfaces: Vec<Value> = self
            .surfaces
            .iter()
            .map(|(key, surface)| {
                json!({
                    "key": format!("{:016x}", key.0),
                    "label": surface.label,
                    "output": surface.output,
                    "frames": surface.frames,
                    "last_age_ms": surface.last_at.map(|at| now.saturating_duration_since(at).as_secs_f64() * MS_PER_S),
                    "build_ms": surface.last_build.as_secs_f64() * MS_PER_S,
                    "interval_ms": surface.last_interval.map(|gap| gap.as_secs_f64() * MS_PER_S),
                })
            })
            .collect();
        surfaces.sort_by(|a, b| {
            (a["label"].as_str(), a["output"].as_str())
                .cmp(&(b["label"].as_str(), b["output"].as_str()))
        });

        json!({
            "samples": self.samples.len(),
            "total_frames": self.total,
            "animating": !intervals.is_empty(),
            "fps": fps,
            "janky": janky,
            "build_ms": stats(&build),
            "interval_ms": interval_stats,
            "frames": recent,
            "surfaces": surfaces,
        })
    }

    /// Per-surface summary aimed at answerable redraw questions: which view
    /// is still drawing while the desktop is idle, and which view's build is
    /// expensive. `sizes` joins the physical-size registry for swapchain
    /// accounting when the surface has registered one.
    pub(crate) fn views(
        &self,
        now: Instant,
        sizes: &HashMap<Key, SurfaceSize>,
    ) -> Value {
        let mut rows: Vec<Value> = self
            .surfaces
            .iter()
            .map(|(key, surface)| {
                let samples: Vec<&Sample> = self
                    .samples
                    .iter()
                    .filter(|sample| sample.key == *key)
                    .collect();
                let builds: Vec<f64> = samples
                    .iter()
                    .map(|sample| sample.build.as_secs_f64() * MS_PER_S)
                    .collect();
                let intervals: Vec<f64> = samples
                    .iter()
                    .filter_map(|sample| {
                        sample
                            .interval
                            .map(|gap| gap.as_secs_f64() * MS_PER_S)
                    })
                    .collect();
                let age_ms = surface
                    .last_at
                    .map(|at| now.saturating_duration_since(at).as_secs_f64() * MS_PER_S);
                let frames_last_second = samples
                    .iter()
                    .filter(|sample| {
                        now.saturating_duration_since(sample.at).as_secs_f64() * MS_PER_S
                            <= VIEW_WINDOW_MS
                    })
                    .count();
                let size = sizes.get(key);
                json!({
                    "key": format!("{:016x}", key.0),
                    "label": surface.label,
                    "output": surface.output,
                    "width": size.map(|s| s.width),
                    "height": size.map(|s| s.height),
                    "estimated_swapchain_bytes": size.map(estimated_swapchain_bytes),
                    "frames": surface.frames,
                    "samples": samples.len(),
                    "frames_last_second": frames_last_second,
                    "age_ms": age_ms,
                    "animating": age_ms.is_some_and(|age| age <= ANIMATING_WITHIN_MS),
                    "build_ms": stats(&builds),
                    "last_build_ms": surface.last_build.as_secs_f64() * MS_PER_S,
                    "interval_ms": stats(&intervals),
                    "last_interval_ms": surface
                        .last_interval
                        .map(|gap| gap.as_secs_f64() * MS_PER_S),
                })
            })
            .collect();
        rows.sort_by(|a, b| {
            (a["label"].as_str(), a["output"].as_str())
                .cmp(&(b["label"].as_str(), b["output"].as_str()))
        });
        json!({
            "samples": self.samples.len(),
            "total_frames": self.total,
            "views": rows,
        })
    }
}

/// Percentiles of `values` (nearest rank): `(p50, p95, p99, max)`.
pub fn percentiles(values: &[f64]) -> Option<(f64, f64, f64, f64)> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    Some((at(0.50), at(0.95), at(0.99), sorted[sorted.len() - 1]))
}

fn stats(values: &[f64]) -> Value {
    match percentiles(values) {
        Some((p50, p95, p99, max)) => json!({
            "p50": p50,
            "p95": p95,
            "p99": p99,
            "max": max,
            "mean": values.iter().sum::<f64>() / values.len() as f64,
        }),
        None => Value::Null,
    }
}

static RING: Mutex<Option<Ring>> = Mutex::new(None);

fn with_ring<R>(f: impl FnOnce(&mut Ring) -> R) -> R {
    let mut guard = RING.lock().unwrap_or_else(|error| error.into_inner());
    f(guard.get_or_insert_with(|| Ring::new(CAPACITY)))
}

/// Times one render of `key`; records when the returned guard drops.
pub struct FrameGuard {
    key: Key,
    start: Instant,
}

/// Starts timing a surface's render. `output` is stored once per key so the
/// report can name the display without allocating per frame.
pub fn frame(key: Key, label: &'static str, output: &str) -> FrameGuard {
    with_ring(|ring| ring.ensure_surface(key, label, output));
    FrameGuard {
        key,
        start: Instant::now(),
    }
}

impl Drop for FrameGuard {
    fn drop(&mut self) {
        let build = self.start.elapsed();
        with_ring(|ring| ring.record(self.key, self.start, build));
    }
}

/// Recent frames and their percentiles.
pub fn frames_report() -> Value {
    with_ring(|ring| ring.report(Instant::now()))
}

/// Shell frame ring plus the compositor's per-output frame timings when the
/// event socket is reachable, so the two diagnostics can be read side by side.
pub fn frames_report_with_compositor(environment: &HashMap<String, String>) -> Value {
    let mut report = frames_report();
    report["compositor_frame_timings"] = match crate::backend::request(
        environment,
        clarion_ipc::Request::FrameTimings,
    ) {
        Ok(clarion_ipc::Response::FrameTimings(timings)) => {
            serde_json::to_value(timings).unwrap_or(Value::Null)
        }
        _ => Value::Null,
    };
    report
}

/// Per-surface redraw/build diagnostics plus swapchain estimates.
pub fn views_report() -> Value {
    let sizes: HashMap<Key, SurfaceSize> = surfaces_snapshot()
        .into_iter()
        .map(|surface| (key(surface.label, &surface.output), surface))
        .collect();
    with_ring(|ring| ring.views(Instant::now(), &sizes))
}

/// `/proc/self/smaps_rollup` lines as `field -> KiB`.
pub fn smaps_rollup(text: &str) -> HashMap<String, u64> {
    text.lines()
        .filter_map(|line| {
            let (field, value) = line.split_once(':')?;
            let value = value.split_whitespace().next()?.parse().ok()?;
            Some((field.trim().to_owned(), value))
        })
        .collect()
}

/// Sums `drm-total-*` / `drm-memory-*` (KiB) and `drm-engine-*` (ns) across
/// one fdinfo text per DRM client. A client's later fds are ignored so a
/// process holding several handles does not double-count its memory.
pub fn drm_usage(fdinfos: &[String]) -> (HashMap<String, u64>, HashMap<String, u64>) {
    let mut memory = HashMap::new();
    let mut engines = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for text in fdinfos {
        let Some(client) = field(text, "drm-client-id") else {
            continue;
        };
        if !seen.insert(client.to_owned()) {
            continue;
        }
        for line in text.lines() {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let Some(value) = value
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<u64>().ok())
            else {
                continue;
            };
            let name = name.trim();
            if let Some(region) = name
                .strip_prefix("drm-memory-")
                .or_else(|| name.strip_prefix("drm-total-"))
            {
                *memory.entry(region.to_owned()).or_insert(0) += value;
            } else if let Some(engine) = name.strip_prefix("drm-engine-") {
                *engines.entry(engine.to_owned()).or_insert(0) += value;
            }
        }
    }
    (memory, engines)
}

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.trim() == key).then(|| value.split_whitespace().next())?
    })
}

/// Builds the memory report from already-read sources (tests use this).
pub fn memory_report_from(smaps_text: &str, fdinfos: &[String], threads: usize) -> Value {
    let smaps = smaps_rollup(smaps_text);
    let (gpu_memory, gpu_engines) = drm_usage(fdinfos);
    let kib = |field: &str| smaps.get(field).copied().unwrap_or(0);
    json!({
        "rss_kib": kib("Rss"),
        "pss_kib": kib("Pss"),
        "anonymous_kib": kib("Anonymous"),
        "swap_kib": kib("Swap"),
        "threads": threads,
        "smaps": smaps,
        "gpu_memory_kib": gpu_memory,
        "gpu_engines_ns": gpu_engines,
    })
}

/// Process memory and GPU memory, read on demand.
pub fn memory_report() -> Value {
    let smaps = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
    let fdinfos = drm_fdinfos();
    let threads = std::fs::read_dir("/proc/self/task")
        .map(|entries| entries.count())
        .unwrap_or(0);
    let mut report = memory_report_from(&smaps, &fdinfos, threads);
    let surfaces = surfaces_snapshot();
    let swapchain: u64 = surfaces.iter().map(estimated_swapchain_bytes).sum();
    report["shell_surfaces"] = serde_json::json!(surfaces
        .iter()
        .map(|surface| serde_json::json!({
            "label": surface.label,
            "output": surface.output,
            "width": surface.width,
            "height": surface.height,
            "estimated_swapchain_bytes": estimated_swapchain_bytes(surface),
        }))
        .collect::<Vec<_>>());
    report["estimated_swapchain_bytes"] = swapchain.into();
    report["service_wakes"] = service_wakes_snapshot(Instant::now());
    report
}

/// Every `/proc/self/fdinfo` file that describes a DRM client.
fn drm_fdinfos() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir("/proc/self/fdinfo") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .filter(|text| text.contains("drm-"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_use_nearest_rank() {
        let (p50, p95, p99, max) = percentiles(&[1., 2., 3., 4., 5.]).unwrap();
        assert_eq!(p50, 3.);
        assert_eq!(p95, 5.);
        assert_eq!(p99, 5.);
        assert_eq!(max, 5.);
        assert!(percentiles(&[]).is_none());
    }

    #[test]
    fn keys_separate_outputs_of_the_same_surface() {
        assert_eq!(key("bar", "DP-1"), key("bar", "DP-1"));
        assert_ne!(key("bar", "DP-1"), key("bar", "eDP-1"));
        assert_ne!(key("bar", "DP-1"), key("dock", "DP-1"));
    }

    #[test]
    fn ring_keeps_only_recent_samples_and_reports_intervals() {
        let mut ring = Ring::new(CAPACITY);
        let base = Instant::now();
        ring.ensure_surface(Key(1), "bar", "DP-1");
        let frames = CAPACITY + 10;
        for i in 0..frames {
            ring.record(
                Key(1),
                base + Duration::from_millis(i as u64 * 16),
                Duration::from_micros(300),
            );
        }
        let report = ring.report(base + Duration::from_millis(frames as u64 * 16));
        assert_eq!(report["total_frames"].as_u64(), Some(frames as u64));
        assert_eq!(report["samples"].as_u64(), Some(CAPACITY as u64));
        let p50 = report["interval_ms"]["p50"].as_f64().unwrap();
        assert!((p50 - 16.0).abs() < 0.01, "{p50}");
        assert_eq!(report["surfaces"][0]["label"], "bar");
        assert_eq!(report["surfaces"][0]["output"], "DP-1");
        assert_eq!(report["animating"], true);
    }

    #[test]
    fn a_long_gap_is_idle_not_a_slow_frame() {
        let mut ring = Ring::new(8);
        let base = Instant::now();
        ring.ensure_surface(Key(1), "dock", "eDP-1");
        ring.record(Key(1), base, Duration::from_millis(1));
        let report = ring.report(base + Duration::from_millis(500));
        assert!(report["interval_ms"].is_null());
        assert_eq!(report["animating"], false);

        ring.record(
            Key(1),
            base + Duration::from_millis(500),
            Duration::from_millis(1),
        );
        let report = ring.report(base + Duration::from_millis(500));
        assert!(
            report["interval_ms"].is_null(),
            "an idle gap is not a frame interval"
        );
    }

    #[test]
    fn a_frame_after_an_idle_gap_reports_the_next_interval() {
        let mut ring = Ring::new(8);
        let base = Instant::now();
        ring.ensure_surface(Key(1), "dock", "eDP-1");
        ring.record(Key(1), base, Duration::from_millis(1));
        let start = base + Duration::from_millis(500);
        ring.record(Key(1), start, Duration::from_millis(1));
        ring.record(
            Key(1),
            start + Duration::from_millis(16),
            Duration::from_millis(1),
        );
        let report = ring.report(start + Duration::from_millis(16));
        let p50 = report["interval_ms"]["p50"].as_f64().unwrap();
        assert!((p50 - 16.0).abs() < 0.01, "{p50}");
    }

    #[test]
    fn smaps_rollup_reads_kib_fields() {
        let text = "Rss:                 1000 kB\n\
                    Pss:                  800 kB\n\
                    Pss_Anon:             500 kB\n\
                    Private_Dirty:        100 kB\n\
                    Anonymous:            700 kB\n\
                    Swap:                   0 kB\n";
        let map = smaps_rollup(text);
        assert_eq!(map["Rss"], 1000);
        assert_eq!(map["Pss"], 800);
        assert_eq!(map["Pss_Anon"], 500);
        assert_eq!(map["Private_Dirty"], 100);
        assert_eq!(map["Anonymous"], 700);
        assert_eq!(map["Swap"], 0);
    }

    #[test]
    fn drm_fdinfo_sums_memory_and_engines_once_per_client() {
        let a = "drm-driver:\tamdgpu\n\
                 drm-client-id:\t7\n\
                 drm-total-vram0:\t1024 KiB\n\
                 drm-engine-render:\t10 ns\n";
        let duplicate = "drm-client-id:\t7\n\
                         drm-total-vram0:\t1024 KiB\n\
                         drm-engine-render:\t10 ns\n";
        let b = "drm-client-id:\t8\n\
                 drm-total-system:\t4096 KiB\n\
                 drm-engine-copy:\t5 ns\n";
        let (memory, engines) = drm_usage(&[a.into(), duplicate.into(), b.into()]);
        assert_eq!(memory["vram0"], 1024, "one client is counted once");
        assert_eq!(memory["system"], 4096);
        assert_eq!(engines["render"], 10);
        assert_eq!(engines["copy"], 5);
    }

    #[test]
    fn service_wakes_are_counted_per_name() {
        service_wake("diagnostics-test");
        service_wake("diagnostics-test");
        let report = service_wakes_snapshot(Instant::now());
        let row = report
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "diagnostics-test")
            .expect("the wake counter is reported");
        assert!(row["count"].as_u64().unwrap() >= 2);
        assert!(row["per_s"].as_f64().unwrap() > 0.);
    }

    #[test]
    fn forgetting_a_surface_drops_its_history() {
        let mut ring = Ring::new(8);
        let base = Instant::now();
        ring.ensure_surface(Key(1), "panel", "eDP-2");
        ring.ensure_surface(Key(2), "bar", "eDP-2");
        ring.record(Key(1), base, Duration::from_millis(1));
        ring.record(Key(2), base, Duration::from_millis(1));
        ring.forget(Key(1));
        let report = ring.report(base);
        assert!(report["surfaces"]
            .as_array()
            .unwrap()
            .iter()
            .all(|surface| surface["label"] != "panel"));
        assert_eq!(report["total_frames"].as_u64(), Some(2));
        assert_eq!(report["samples"].as_u64(), Some(1));
    }

    #[test]
    fn compositor_frame_timings_are_optional_in_the_frames_report() {
        let report = frames_report_with_compositor(&HashMap::new());
        assert!(report["samples"].is_u64());
        assert!(report.get("compositor_frame_timings").is_some());
    }

    #[test]
    fn swapchain_estimate_uses_four_rgba_images() {
        let surface = SurfaceSize {
            label: "desktop",
            output: "DP-1".into(),
            width: 3840,
            height: 2160,
        };
        assert_eq!(estimated_swapchain_bytes(&surface), 3840 * 2160 * 16);
    }

    #[test]
    fn documented_swapchain_budget_table_and_thresholds() {
        // Keep in sync with docs/native-shell.md's per-surface budget table.
        let rows = [
            ("desktop", 3840, 2160, 132_710_400_u64),
            ("desktop", 3200, 2000, 102_400_000),
            ("dock", 2970, 247, 11_737_440),
            ("bar", 3840, 40, 2_457_600),
            ("panel", 420, 520, 3_494_400),
        ];
        let mut total = 0;
        for (label, width, height, expected) in rows {
            let surface = SurfaceSize {
                label,
                output: "DP-1".into(),
                width,
                height,
            };
            assert_eq!(estimated_swapchain_bytes(&surface), expected, "{label}");
            total += expected;
        }
        assert!(
            total <= 260 * 1024 * 1024,
            "the documented sample rows stay inside the 260 MiB audit envelope"
        );
        let desktop_4k = SurfaceSize {
            label: "desktop",
            output: "DP-1".into(),
            width: 3840,
            height: 2160,
        };
        assert!(
            estimated_swapchain_bytes(&desktop_4k) <= 160 * 1024 * 1024,
            "one full-output 4K desktop swapchain must stay below 160 MiB"
        );
    }

    #[test]
    fn memory_report_groups_smaps_and_gpu_memory() {
        let report = memory_report_from(
            "Rss: 2000 kB\nPss: 1500 kB\nAnonymous: 900 kB\nSwap: 0 kB\n",
            &["drm-client-id:\t1\ndrm-total-vram0:\t2048 KiB\n".into()],
            12,
        );
        assert_eq!(report["smaps"]["Rss"], 2000);
        assert_eq!(report["smaps"]["Pss"], 1500);
        assert_eq!(report["threads"], 12);
        assert_eq!(report["gpu_memory_kib"]["vram0"], 2048);
    }

    #[test]
    fn views_report_separates_hot_and_idle_surfaces_with_build_stats() {
        let mut ring = Ring::new(16);
        let base = Instant::now();
        ring.ensure_surface(Key(1), "bar", "DP-1");
        ring.ensure_surface(Key(2), "dock", "DP-1");
        for index in 0..4 {
            ring.record(
                Key(1),
                base + Duration::from_millis(index * 16),
                Duration::from_millis(2),
            );
        }
        ring.record(Key(2), base, Duration::from_millis(9));
        let mut sizes = HashMap::new();
        sizes.insert(
            Key(1),
            SurfaceSize {
                label: "bar",
                output: "DP-1".into(),
                width: 3840,
                height: 38,
            },
        );
        let now = base + Duration::from_millis(260);
        let report = ring.views(now, &sizes);
        let views = report["views"].as_array().unwrap();
        assert_eq!(views.len(), 2);
        let bar = views.iter().find(|view| view["label"] == "bar").unwrap();
        assert_eq!(bar["frames"], 4);
        assert_eq!(bar["frames_last_second"], 4);
        assert_eq!(bar["animating"], true);
        assert_eq!(bar["width"], 3840);
        assert_eq!(bar["estimated_swapchain_bytes"], 3840 * 38 * 16);
        let p50 = bar["build_ms"]["p50"].as_f64().unwrap();
        assert!((p50 - 2.0).abs() < 0.01, "{p50}");
        let interval = bar["interval_ms"]["p50"].as_f64().unwrap();
        assert!((interval - 16.0).abs() < 0.01, "{interval}");
        let dock = views.iter().find(|view| view["label"] == "dock").unwrap();
        assert_eq!(dock["frames"], 1);
        assert_eq!(dock["animating"], false);
        assert!(dock.get("width").is_some_and(Value::is_null));
    }

    #[test]
    fn views_report_marks_an_old_surface_idle() {
        let mut ring = Ring::new(8);
        let base = Instant::now();
        ring.ensure_surface(Key(3), "panel", "eDP-1");
        ring.record(Key(3), base, Duration::from_millis(1));
        let report = ring.views(base + Duration::from_millis(2000), &HashMap::new());
        let panel = &report["views"][0];
        assert_eq!(panel["frames_last_second"], 0);
        assert_eq!(panel["animating"], false);
        assert!(panel["age_ms"].as_f64().unwrap() > 1500.0);
    }
}
