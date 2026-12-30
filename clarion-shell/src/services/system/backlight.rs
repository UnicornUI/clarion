//! Backlight actor: sysfs levels, kernel `poll(2)` notifications, logind writes.

use std::os::fd::AsRawFd as _;
use std::os::unix::fs::FileExt as _;
use std::path::Path;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures::FutureExt as _;

use super::{BacklightState, SystemCommand, SystemUpdate};
use crate::backend;
use crate::preferences::Environment;
use crate::services::actor::proxy;
use crate::services::{runtime, Event};

const BACKLIGHT_ROOT: &str = "/sys/class/backlight";
const RESYNC: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
struct BacklightDevice {
    name: String,
    brightness: u32,
    max: u32,
}

fn read_u32(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn read_device(root: &Path, name: &str) -> Option<BacklightDevice> {
    let dir = root.join(name);
    let max = read_u32(&dir.join("max_brightness"))?;
    if max == 0 {
        return None;
    }
    let brightness = read_u32(&dir.join("brightness"))?.min(max);
    Some(BacklightDevice {
        name: name.to_owned(),
        brightness,
        max,
    })
}

/// Firmware interfaces beat platform ones beat raw registers, then the
/// finest range; mirrors the kernel's preference order.
fn preferred(root: &Path) -> Option<BacklightDevice> {
    let rank = |name: &str| {
        match std::fs::read_to_string(root.join(name).join("type"))
            .unwrap_or_default()
            .trim()
        {
            "firmware" => 0,
            "platform" => 1,
            _ => 2,
        }
    };
    let mut devices: Vec<_> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            read_device(root, &name).map(|device| (rank(&name), u32::MAX - device.max, device))
        })
        .collect();
    devices.sort_by_key(|(rank, inverse_max, _)| (*rank, *inverse_max));
    devices.into_iter().next().map(|(_, _, device)| device)
}

fn raw_for(device: &BacklightDevice, level: f32) -> u32 {
    let raw = (level.clamp(0., 1.) * device.max as f32).round() as u32;
    raw.clamp(1, device.max)
}

/// Reads a sysfs attribute from offset 0 without moving the file offset.
///
/// `poll(2)` on these attributes is level-triggered: the notification stays
/// asserted until the attribute is read. A plain `read()` leaves the offset at
/// EOF, so every later read returns 0 bytes, never clears the notification and
/// turns the watcher into a 100% CPU loop after the first brightness change.
fn pread_u32(file: &std::fs::File) -> Option<u32> {
    // A sysfs attribute is served atomically; one read at offset 0 is the
    // whole value.
    let mut buffer = [0u8; 32];
    let read = file.read_at(&mut buffer, 0).ok()?;
    std::str::from_utf8(&buffer[..read])
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Watches the kernel's POLLPRI notification, with a slow resync for drivers
/// that never notify.
fn watch(device: BacklightDevice, updates: Sender<BacklightDevice>) {
    let dir = Path::new(BACKLIGHT_ROOT).join(&device.name);
    let notify = if dir.join("actual_brightness").exists() {
        dir.join("actual_brightness")
    } else {
        dir.join("brightness")
    };
    let level = dir.join("brightness");
    let Ok(file) = std::fs::File::open(&notify) else {
        return;
    };
    let mut last = device.brightness;
    loop {
        let value = read_u32(&level).unwrap_or(last).min(device.max);
        if value != last {
            last = value;
            if updates
                .send_blocking(BacklightDevice {
                    brightness: value,
                    ..device.clone()
                })
                .is_err()
            {
                return;
            }
        }
        if updates.is_closed() {
            return;
        }
        let mut fd = libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLPRI | libc::POLLERR,
            revents: 0,
        };
        let started = std::time::Instant::now();
        let result = unsafe { libc::poll(&mut fd, 1, RESYNC.as_millis() as i32) };
        if result < 0 {
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                std::thread::sleep(Duration::from_secs(1));
            }
            continue;
        }
        // Drain the notify attribute so the next poll blocks again.
        let _ = pread_u32(&file);
        if started.elapsed() < Duration::from_millis(20) {
            // A driver that keeps reporting POLLERR must not spin this thread.
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

pub fn start(events: Sender<Event>, environment: Environment) -> Sender<SystemCommand> {
    let (commands, incoming) = async_channel::bounded(16);
    let (updates_tx, updates) = async_channel::bounded(8);
    let root = Path::new(BACKLIGHT_ROOT);
    let device = preferred(root);
    let keep = updates_tx.clone();
    if let Some(device) = device.clone() {
        let _ = std::thread::Builder::new()
            .name("clarion-backlight".into())
            .spawn(move || watch(device, updates_tx));
    }
    runtime::spawn(
        "system-backlight",
        run(events, incoming, updates, Some(keep), environment, device),
    );
    commands
}

async fn emit(events: &Sender<Event>, device: Option<&BacklightDevice>) {
    let update = SystemUpdate::Backlight(BacklightState {
        brightness: device.map(|device| f64::from(device.brightness) / f64::from(device.max)),
        available: device.is_some(),
    });
    let _ = events.send(Event::System(update)).await;
}

async fn set_logind(name: &str, raw: u32) -> anyhow::Result<()> {
    let connection = runtime::system().await?;
    let session = proxy(
        &connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1/session/auto",
        "org.freedesktop.login1.Session",
    )
    .await?;
    let _: () = session
        .call("SetBrightness", &("backlight", name, raw))
        .await?;
    Ok(())
}

async fn run(
    events: Sender<Event>,
    commands: Receiver<SystemCommand>,
    updates: Receiver<BacklightDevice>,
    keep: Option<Sender<BacklightDevice>>,
    environment: Environment,
    mut device: Option<BacklightDevice>,
) {
    let _keep = keep;
    emit(&events, device.as_ref()).await;
    loop {
        crate::diagnostics::service_wake("backlight");
        let command = commands.recv();
        let update = updates.recv();
        futures::pin_mut!(command, update);
        futures::select_biased! {
            command = command.fuse() => match command {
                Ok(SystemCommand::Shutdown) | Err(_) => return,
                Ok(SystemCommand::Backlight(super::BacklightCommand::Set { output, value })) => {
                    let env = environment.clone();
                    let output_for_ipc = output.clone();
                    let hdr = runtime::unblock(move || {
                        backend::set_output_brightness(&env, &output_for_ipc, value)
                    })
                    .await;
                    match hdr {
                        Ok(true) => {}
                        Ok(false) => {
                            if let Some(current) = &device {
                                let raw = raw_for(current, value as f32);
                                if let Err(error) = set_logind(&current.name, raw).await {
                                    eprintln!("backlight: {error:#}");
                                }
                                device = read_device(Path::new(BACKLIGHT_ROOT), &current.name)
                                    .or(device);
                            }
                        }
                        Err(error) => eprintln!("backlight: {error:#}"),
                    }
                    emit(&events, device.as_ref()).await;
                }
                Ok(_) => {}
            },
            update = update.fuse() => if let Ok(next) = update {
                emit(&events, Some(&next)).await;
                device = Some(next);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_prefers_firmware_then_finest_range() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("backlight");
        for (name, kind, max) in [
            ("raw", "raw", 255),
            ("fw", "firmware", 100),
            ("plat", "platform", 200),
        ] {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("type"), kind).unwrap();
            std::fs::write(dir.join("max_brightness"), max.to_string()).unwrap();
            std::fs::write(dir.join("brightness"), (max / 2).to_string()).unwrap();
        }
        assert_eq!(preferred(&root).unwrap().name, "fw");
    }

    #[test]
    fn raw_for_keeps_one_percent_visible() {
        let device = BacklightDevice {
            name: "x".into(),
            brightness: 0,
            max: 100,
        };
        assert_eq!(raw_for(&device, 0.0), 1);
        assert_eq!(raw_for(&device, 0.5), 50);
        assert_eq!(raw_for(&device, 1.0), 100);
    }

    #[test]
    fn the_notify_attribute_is_reread_from_the_start() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("actual_brightness");
        std::fs::write(&path, "274\n").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        assert_eq!(pread_u32(&file), Some(274));
        // The kernel clears the level-triggered notification when the
        // attribute is read again; reading at EOF would return `None` and the
        // watcher would spin on poll forever.
        assert_eq!(pread_u32(&file), Some(274));
        std::fs::write(&path, "300\n").unwrap();
        assert_eq!(pread_u32(&file), Some(300));
    }
}
