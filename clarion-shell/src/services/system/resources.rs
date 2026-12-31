//! System resource actor: CPU, memory, load and GPU samples for the bar and
//! detail card.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use futures::FutureExt as _;

use super::{GpuReading, ResourcesState, SystemCommand, SystemUpdate};
use crate::services::{runtime, Event};

/// Number of 1.5-second samples kept for the bar/card sparklines (~60 s).
const HISTORY: usize = 40;
/// CPU/memory/load sampling period.
const SAMPLE_INTERVAL: Duration = Duration::new(1, 500_000_000);
/// GPU readings are refreshed at most this often (nvidia-smi spawns a tool).
const GPU_INTERVAL: Duration = Duration::from_secs(3);
const KIB: u64 = 1024;
const MIB: u64 = 1024 * 1024;

/// Starts the resources actor and returns its command sender.
pub(crate) fn start(events: Sender<Event>) -> Sender<SystemCommand> {
    let (tx, rx) = async_channel::bounded(8);
    runtime::spawn("system-resources", run(events, rx));
    tx
}

#[derive(Clone, Copy, Debug)]
struct CpuTimes {
    idle: u64,
    total: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MemorySample {
    used: u64,
    total: u64,
    swap_used: u64,
    swap_total: u64,
}

fn parse_cpu_stat(text: &str) -> Option<CpuTimes> {
    let line = text.lines().find(|line| line.starts_with("cpu "))?;
    let values: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .filter_map(|value| value.parse().ok())
        .collect();
    if values.len() < 4 {
        return None;
    }
    let idle = values[3].saturating_add(values.get(4).copied().unwrap_or(0));
    let total = values.iter().copied().sum();
    Some(CpuTimes { idle, total })
}

fn cpu_usage(previous: Option<&CpuTimes>, current: &CpuTimes) -> Option<f32> {
    let previous = previous?;
    let total = current.total.checked_sub(previous.total)?;
    if total == 0 {
        return None;
    }
    let idle = current.idle.saturating_sub(previous.idle);
    Some((1. - idle as f32 / total as f32).clamp(0., 1.))
}

fn parse_memory(text: &str) -> MemorySample {
    let field = |name: &str| -> u64 {
        text.lines()
            .find_map(|line| {
                let (key, rest) = line.split_once(':')?;
                (key == name)
                    .then(|| rest.split_whitespace().next()?.parse::<u64>().ok())
                    .flatten()
            })
            .unwrap_or(0)
            .saturating_mul(KIB)
    };
    let total = field("MemTotal");
    let available = field("MemAvailable");
    let available = if available == 0 {
        field("MemFree")
            .saturating_add(field("Buffers"))
            .saturating_add(field("Cached"))
    } else {
        available
    };
    let swap_total = field("SwapTotal");
    let swap_free = field("SwapFree");
    MemorySample {
        used: total.saturating_sub(available),
        total,
        swap_used: swap_total.saturating_sub(swap_free),
        swap_total,
    }
}

fn parse_loadavg(text: &str) -> [f32; 3] {
    let mut values = text
        .split_whitespace()
        .filter_map(|value| value.parse::<f32>().ok());
    [
        values.next().unwrap_or(0.),
        values.next().unwrap_or(0.),
        values.next().unwrap_or(0.),
    ]
}

fn parse_uptime(text: &str) -> u64 {
    text.split_whitespace()
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.)
        .map(|value| value as u64)
        .unwrap_or(0)
}

fn parse_number<T: std::str::FromStr>(field: Option<&str>) -> Option<T> {
    let field = field?.trim();
    if field.is_empty() || field.starts_with("[") {
        return None;
    }
    field.parse().ok()
}

fn parse_nvidia_gpu(text: &str) -> Option<GpuReading> {
    let line = text.lines().find(|line| !line.trim().is_empty())?;
    let fields: Vec<&str> = line.split(',').map(str::trim).collect();
    if fields.len() < 5 {
        return None;
    }
    let name = if fields[0].is_empty() || fields[0].starts_with('[') {
        String::new()
    } else {
        fields[0].to_owned()
    };
    let mib = |field: Option<&str>| parse_number::<u64>(field).map(|mib| mib.saturating_mul(MIB));
    Some(GpuReading {
        name,
        utilization: parse_number::<f32>(Some(fields[1])).map(|p| (p / 100.).clamp(0., 1.)),
        memory_used: mib(Some(fields[2])),
        memory_total: mib(Some(fields[3])),
        temperature_c: parse_number::<f32>(Some(fields[4])),
    })
}

fn read_trim(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn read_number<T: std::str::FromStr>(path: impl AsRef<Path>) -> Option<T> {
    read_trim(path)?.parse().ok()
}

fn read_hwmon_temp(dir: &Path) -> Option<f32> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    entries.sort();
    for entry in entries {
        if let Some(value) = read_number::<f32>(entry.join("temp1_input")) {
            if (-40_000. ..=150_000.).contains(&value) {
                return Some(value / 1000.);
            }
        }
    }
    None
}

fn read_sysfs_gpu(root: &Path) -> Option<GpuReading> {
    let drm = root.join("sys/class/drm");
    let mut cards: Vec<(u32, PathBuf)> = std::fs::read_dir(drm)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let index = name.to_string_lossy().strip_prefix("card")?.parse::<u32>().ok()?;
            Some((index, entry.path()))
        })
        .collect();
    cards.sort_by_key(|(index, _)| *index);
    let mut fallback = None;
    for (_, card) in cards {
        let device = card.join("device");
        let uevent = std::fs::read_to_string(device.join("uevent")).unwrap_or_default();
        let field = |key: &str| {
            uevent
                .lines()
                .find_map(|line| line.strip_prefix(key))
                .map(str::trim)
                .unwrap_or_default()
        };
        let name = match field("DRIVER=") {
            "nvidia" => "NVIDIA GPU",
            "amdgpu" | "radeon" => "AMD GPU",
            "i915" | "xe" => "Intel GPU",
            "" => continue,
            _ => "GPU",
        };
        let reading = GpuReading {
            name: name.to_owned(),
            utilization: read_number::<f32>(device.join("gpu_busy_percent"))
                .map(|percent| (percent / 100.).clamp(0., 1.)),
            memory_used: read_number::<u64>(device.join("mem_info_vram_used")),
            memory_total: read_number::<u64>(device.join("mem_info_vram_total"))
                .filter(|total| *total > 0),
            temperature_c: read_hwmon_temp(&device.join("hwmon")),
        };
        if reading.utilization.is_some() {
            return Some(reading);
        }
        if fallback.is_none()
            && (reading.memory_total.is_some() || reading.temperature_c.is_some())
        {
            fallback = Some(reading);
        }
    }
    fallback
}

fn nvidia_smi_path() -> Option<&'static PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt as _;
        std::env::var_os("PATH")
            .into_iter()
            .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
            .map(|dir| dir.join("nvidia-smi"))
            .find(|path| {
                std::fs::metadata(path)
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
    })
    .as_ref()
}

/// Reads the primary GPU: NVIDIA through nvidia-smi, otherwise DRM sysfs.
fn read_gpu() -> Option<GpuReading> {
    if let Some(binary) = nvidia_smi_path() {
        if let Ok(output) = Command::new(binary)
            .args([
                "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
                "--format=csv,noheader,nounits",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            if output.status.success() {
                if let Some(gpu) = parse_nvidia_gpu(&String::from_utf8_lossy(&output.stdout)) {
                    return Some(gpu);
                }
            }
        }
    }
    read_sysfs_gpu(Path::new("/"))
}

fn read_cpu() -> Option<CpuTimes> {
    parse_cpu_stat(&std::fs::read_to_string("/proc/stat").ok()?)
}

fn read_memory() -> MemorySample {
    parse_memory(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default())
}

fn read_load() -> [f32; 3] {
    parse_loadavg(&std::fs::read_to_string("/proc/loadavg").unwrap_or_default())
}

fn read_uptime() -> u64 {
    parse_uptime(&std::fs::read_to_string("/proc/uptime").unwrap_or_default())
}

fn read_cpu_freq_ghz() -> Option<f32> {
    let mut sum = 0.;
    let mut count = 0u32;
    if let Ok(entries) = std::fs::read_dir("/sys/devices/system/cpu/cpufreq") {
        for entry in entries.flatten() {
            if let Some(khz) =
                read_number::<f32>(entry.path().join("scaling_cur_freq"))
            {
                if khz > 0. {
                    sum += khz / 1_000_000.;
                    count += 1;
                }
            }
        }
    }
    if count > 0 {
        return Some(sum / count as f32);
    }
    let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    for line in text.lines().filter(|line| line.starts_with("cpu MHz")) {
        if let Some(mhz) = line
            .split_once(':')
            .and_then(|(_, value)| value.trim().parse::<f32>().ok())
        {
            sum += mhz / 1000.;
            count += 1;
        }
    }
    (count > 0).then_some(sum / count as f32)
}

fn read_cpu_temp_c() -> Option<f32> {
    let entries = std::fs::read_dir("/sys/class/hwmon").ok()?;
    for entry in entries.flatten() {
        let name = std::fs::read_to_string(entry.path().join("name")).unwrap_or_default();
        if matches!(
            name.trim(),
            "k10temp" | "coretemp" | "zenpower" | "cpu_thermal" | "acpitz"
        ) {
            if let Some(raw) = read_number::<f32>(entry.path().join("temp1_input")) {
                if (-40_000. ..=150_000.).contains(&raw) {
                    return Some(raw / 1000.);
                }
            }
        }
    }
    None
}

fn push_history(history: &mut Vec<f32>, value: f32) {
    if history.len() == HISTORY {
        history.remove(0);
    }
    history.push(value);
}

async fn run(events: Sender<Event>, commands: Receiver<SystemCommand>) {
    let mut previous_cpu = read_cpu();
    let mut cpu_history = Vec::new();
    let mut memory_history = Vec::new();
    let mut gpu_history = Vec::new();
    let mut gpu: Option<GpuReading> = None;
    let mut gpu_at: Option<Instant> = None;
    loop {
        let timer = runtime::sleep(SAMPLE_INTERVAL);
        let command = commands.recv();
        futures::pin_mut!(timer, command);
        futures::select_biased! {
            command = command.fuse() => match command {
                Ok(SystemCommand::Shutdown) | Err(_) => return,
                Ok(_) => continue,
            },
            _ = timer.fuse() => {}
        }
        crate::diagnostics::service_wake("resources");
        let current_cpu = read_cpu();
        let cpu = current_cpu
            .as_ref()
            .and_then(|current| cpu_usage(previous_cpu.as_ref(), current))
            .unwrap_or(0.);
        previous_cpu = current_cpu;
        let memory = read_memory();
        let memory_fraction = if memory.total == 0 {
            0.
        } else {
            (memory.used as f64 / memory.total as f64).clamp(0., 1.) as f32
        };
        let now = Instant::now();
        if gpu_at.is_none_or(|at| now.duration_since(at) >= GPU_INTERVAL) {
            gpu = runtime::unblock(read_gpu).await;
            gpu_at = Some(now);
        }
        push_history(&mut cpu_history, cpu);
        push_history(&mut memory_history, memory_fraction);
        if let Some(reading) = gpu.as_ref() {
            push_history(&mut gpu_history, reading.utilization.unwrap_or(0.));
        }
        let state = ResourcesState {
            available: true,
            cpu,
            cpu_history: cpu_history.clone(),
            memory_used: memory.used,
            memory_total: memory.total,
            memory_history: memory_history.clone(),
            swap_used: memory.swap_used,
            swap_total: memory.swap_total,
            load: read_load(),
            uptime_secs: read_uptime(),
            cpu_freq_ghz: read_cpu_freq_ghz(),
            cpu_temp_c: read_cpu_temp_c(),
            gpu: gpu.clone(),
            gpu_history: gpu_history.clone(),
        };
        if events
            .send(Event::System(SystemUpdate::Resources(state)))
            .await
            .is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn cpu_usage_uses_the_delta_between_stats() {
        let first = parse_cpu_stat("cpu  100 0 50 850 0 0 0 0 0 0\n").unwrap();
        let second = parse_cpu_stat("cpu  160 0 70 960 10 0 0 0 0 0\n").unwrap();
        let usage = cpu_usage(Some(&first), &second).unwrap();
        assert!((usage - 0.4).abs() < 0.001, "{usage}");
        assert_eq!(cpu_usage(Some(&second), &second), None);
    }

    #[test]
    fn memory_load_and_uptime_parse_procfs() {
        let memory = parse_memory(
            "MemTotal:        8000 kB\nMemFree:         1000 kB\nMemAvailable:    3000 kB\nSwapTotal:       2000 kB\nSwapFree:        1500 kB\n",
        );
        assert_eq!(memory.total, 8000 * 1024);
        assert_eq!(memory.used, 5000 * 1024);
        assert_eq!(memory.swap_total, 2000 * 1024);
        assert_eq!(memory.swap_used, 500 * 1024);
        assert_eq!(parse_loadavg("1.25 0.50 0.25 2/300 1234\n"), [1.25, 0.50, 0.25]);
        assert_eq!(parse_uptime("12345.67 999.0\n"), 12345);
    }

    #[test]
    fn nvidia_smi_rows_parse_load_vram_and_temperature() {
        let gpu = parse_nvidia_gpu(
            "NVIDIA GeForce RTX 4060 Laptop GPU, 7, 3725, 8188, 46\n",
        )
        .unwrap();
        assert_eq!(gpu.name, "NVIDIA GeForce RTX 4060 Laptop GPU");
        assert!((gpu.utilization.unwrap() - 0.07).abs() < 0.001);
        assert_eq!(gpu.memory_used, Some(3725 * 1024 * 1024));
        assert_eq!(gpu.memory_total, Some(8188 * 1024 * 1024));
        assert_eq!(gpu.temperature_c, Some(46.0));
        assert!(parse_nvidia_gpu("\n").is_none());
        let unavailable = parse_nvidia_gpu("GPU, [N/A], [N/A], [N/A], [N/A]\n").unwrap();
        assert_eq!(unavailable.name, "GPU");
        assert_eq!(unavailable.utilization, None);
        assert_eq!(unavailable.memory_total, None);
    }

    #[test]
    fn sysfs_gpu_reads_busy_vram_and_temperature() {
        let root = tempfile::tempdir().unwrap();
        let device = root.path().join("sys/class/drm/card1/device");
        std::fs::create_dir_all(device.join("hwmon/hwmon0")).unwrap();
        std::fs::write(
            device.join("uevent"),
            "DRIVER=amdgpu\nPCI_ID=1002:1234\nPCI_SLOT_NAME=0000:03:00.0\n",
        )
        .unwrap();
        std::fs::write(device.join("gpu_busy_percent"), "37\n").unwrap();
        std::fs::write(device.join("mem_info_vram_used"), "1073741824\n").unwrap();
        std::fs::write(device.join("mem_info_vram_total"), "4294967296\n").unwrap();
        std::fs::write(device.join("hwmon/hwmon0/temp1_input"), "53000\n").unwrap();
        let gpu = read_sysfs_gpu(root.path()).unwrap();
        assert_eq!(gpu.name, "AMD GPU");
        assert!((gpu.utilization.unwrap() - 0.37).abs() < 0.001);
        assert_eq!(gpu.memory_used, Some(1073741824));
        assert_eq!(gpu.memory_total, Some(4294967296));
        assert_eq!(gpu.temperature_c, Some(53.0));
        assert!(read_sysfs_gpu(Path::new("/nonexistent/clarion-test")).is_none());
    }

    #[test]
    fn history_ring_keeps_the_latest_samples() {
        let mut history = Vec::new();
        for value in 0..(HISTORY + 3) {
            push_history(&mut history, value as f32);
        }
        assert_eq!(history.len(), HISTORY);
        assert_eq!(history.first(), Some(&3.0));
        assert_eq!(history.last().copied(), Some((HISTORY + 2) as f32));
    }
}
