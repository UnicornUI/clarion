//! Power actor: UPower batteries + power-profiles-daemon, sysfs fallback.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures::StreamExt as _;
use zbus::Connection;
use zbus::proxy::MethodFlags;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::{BatteryStatus, PowerCommand, PowerState, SystemCommand, SystemUpdate};
use crate::backend;
use crate::power::PowerProfile;
use crate::services::actor::{next_wake, proxy, signals_from, Wake};
use crate::services::{runtime, Event};

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const DEVICE_IFACE: &str = "org.freedesktop.UPower.Device";
const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";
const PROFILES: [(&str, &str, &str); 2] = [
    (
        "net.hadess.PowerProfiles",
        "/net/hadess/PowerProfiles",
        "net.hadess.PowerProfiles",
    ),
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
        "org.freedesktop.UPower.PowerProfiles",
    ),
];
const DEBOUNCE: Duration = Duration::from_millis(300);
const FALLBACK: Duration = Duration::from_secs(30);

fn float(map: &HashMap<String, OwnedValue>, key: &str) -> Option<f64> {
    map.get(key).and_then(|value| f64::try_from(value).ok())
}

fn uint(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u32> {
    map.get(key).and_then(|value| u32::try_from(value).ok())
}

fn boolean(map: &HashMap<String, OwnedValue>, key: &str) -> bool {
    map.get(key)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false)
}

fn string(map: &HashMap<String, OwnedValue>, key: &str) -> String {
    map.get(key)
        .and_then(|value| String::try_from(value.try_clone().ok()?).ok())
        .unwrap_or_default()
}

fn status_from(state: u32) -> BatteryStatus {
    match state {
        1 | 5 => BatteryStatus::Charging,
        2 | 3 | 6 => BatteryStatus::Discharging,
        4 => BatteryStatus::Full,
        _ => BatteryStatus::Unknown,
    }
}

fn device_state(map: &HashMap<String, OwnedValue>) -> Option<(f64, BatteryStatus, Option<f64>)> {
    if uint(map, "Type") != Some(2) || !boolean(map, "IsPresent") {
        return None;
    }
    let percent = float(map, "Percentage")? / 100.0;
    let status = status_from(uint(map, "State").unwrap_or(0));
    let health = match (float(map, "EnergyFull"), float(map, "EnergyFullDesign")) {
        (Some(full), Some(design)) if design > 0. => Some((full / design).clamp(0., 1.)),
        _ => None,
    };
    Some((percent, status, health))
}

fn charge_limit(map: &HashMap<String, OwnedValue>) -> Option<f64> {
    if !boolean(map, "ChargeThresholdSupported") {
        return None;
    }
    uint(map, "ChargeThresholdEnd").map(|end| f64::from(end) / 100.0)
}

async fn read_profiles(connection: &Connection) -> Option<(Option<PowerProfile>, Vec<PowerProfile>)> {
    for (destination, path, _interface) in PROFILES {
        let Ok(properties) =
            proxy(connection, destination, path, PROPERTIES_IFACE).await
        else {
            continue;
        };
        let active: String = properties.get_property("ActiveProfile").await.unwrap_or_default();
        let available: Vec<HashMap<String, OwnedValue>> =
            properties.get_property("Profiles").await.unwrap_or_default();
        let profiles: Vec<PowerProfile> = available
            .iter()
            .filter_map(|profile| PowerProfile::from_name(&string(profile, "Profile")))
            .collect();
        if !profiles.is_empty() {
            return Some((PowerProfile::from_name(&active), profiles));
        }
    }
    None
}

async fn read_upower(connection: &Connection) -> Option<PowerState> {
    let root = proxy(connection, UPOWER, UPOWER_PATH, UPOWER).await.ok()?;
    let paths: Vec<OwnedObjectPath> = root.call("EnumerateDevices", &()).await.ok()?;
    let on_battery: bool = root.get_property("OnBattery").await.unwrap_or(false);

    let mut percent = Vec::new();
    let mut status = None;
    let mut health = None;
    let mut limit = None;
    for path in paths {
        let Ok(properties) = proxy(
            connection,
            UPOWER,
            path.as_str(),
            PROPERTIES_IFACE,
        )
        .await
        else {
            continue;
        };
        let Ok(map): Result<HashMap<String, OwnedValue>, _> =
            properties.call("GetAll", &(DEVICE_IFACE,)).await
        else {
            continue;
        };
        if let Some((battery, battery_status, battery_health)) = device_state(&map) {
            percent.push(battery);
            status.get_or_insert(battery_status);
            health = health.or(battery_health);
            limit = limit.or_else(|| charge_limit(&map));
        }
    }

    let sysfs = backend::battery_snapshot(Path::new("/sys/class/power_supply"));
    let battery = if percent.is_empty() {
        sysfs.percent
    } else {
        Some(percent.iter().sum::<f64>() / percent.len() as f64)
    };
    let (profile, profiles) = match read_profiles(connection).await {
        Some(profiles) => profiles,
        None => sysfs_profiles(),
    };
    Some(PowerState {
        battery,
        status: status.unwrap_or(sysfs.status),
        health: health.or(sysfs.health),
        ac_online: !on_battery,
        profile,
        profiles,
        charge_limit: limit.or(sysfs.charge_limit),
        settled: false,
        available: true,
    })
}

fn sysfs_profiles() -> (Option<PowerProfile>, Vec<PowerProfile>) {
    crate::power::sysfs_snapshot(Path::new("/sys/firmware/acpi")).unwrap_or((None, Vec::new()))
}

async fn read_state() -> PowerState {
    if let Ok(connection) = runtime::system().await {
        if let Some(state) = read_upower(&connection).await {
            return state;
        }
    }
    let sysfs = backend::battery_snapshot(Path::new("/sys/class/power_supply"));
    let (profile, profiles) = sysfs_profiles();
    PowerState {
        battery: sysfs.percent,
        status: sysfs.status,
        health: sysfs.health,
        ac_online: sysfs.ac_online,
        profile,
        profiles: profiles.clone(),
        charge_limit: sysfs.charge_limit,
        settled: false,
        available: sysfs.percent.is_some() || !profiles.is_empty(),
    }
}

async fn set_profile(profile: PowerProfile) -> anyhow::Result<()> {
    if let Ok(connection) = runtime::system().await {
        for (destination, path, interface) in PROFILES {
            let Ok(properties) =
                proxy(&connection, destination, path, PROPERTIES_IFACE).await
            else {
                continue;
            };
            let value = Value::from(profile.id());
            let result: zbus::Result<Option<()>> = properties
                .call_with_flags::<_, _, ()>(
                    "Set",
                    MethodFlags::AllowInteractiveAuth.into(),
                    &(interface, "ActiveProfile", value),
                )
                .await;
            if result.is_ok() {
                return Ok(());
            }
        }
    }
    runtime::unblock(move || backend::set_power_profile(profile)).await
}

async fn set_charge_limit(limit: u8) -> anyhow::Result<()> {
    runtime::unblock(move || {
        backend::set_battery_charge_limit(
            Path::new("/sys/class/power_supply"),
            limit.min(100),
        )
    })
    .await
}

async fn signal_stream() -> futures::stream::SelectAll<futures::stream::BoxStream<'static, ()>> {
    let mut streams: Vec<futures::stream::BoxStream<'static, ()>> = Vec::new();
    if let Ok(connection) = runtime::system().await {
        for sender in [UPOWER, PROFILES[0].0, PROFILES[1].0] {
            if let Ok(signals) = signals_from(&connection, sender).await {
                streams.push(signals.map(|_| ()).boxed());
            }
        }
    }
    futures::stream::select_all(streams)
}

pub fn start(events: Sender<Event>) -> Sender<SystemCommand> {
    let (commands, incoming) = async_channel::bounded(16);
    runtime::spawn("system-power", run(events, incoming));
    commands
}

async fn run(events: Sender<Event>, commands: Receiver<SystemCommand>) {
    let mut signals = signal_stream().await;
    let mut last: Option<PowerState> = None;
    let mut settled = false;

    loop {
        let mut state = read_state().await;
        state.settled = settled;
        settled = false;
        if last.as_ref() != Some(&state) {
            let _ = events
                .send(Event::System(SystemUpdate::Power(state.clone())))
                .await;
            last = Some(state);
        }

        match next_wake("power", &mut signals, &commands, DEBOUNCE, FALLBACK).await {
            Wake::Command(SystemCommand::Shutdown) | Wake::Closed => return,
            Wake::Command(SystemCommand::Power(PowerCommand::SetProfile(profile))) => {
                if let Err(error) = set_profile(profile).await {
                    eprintln!("power: set profile: {error:#}");
                }
                settled = true;
            }
            Wake::Command(SystemCommand::Power(PowerCommand::SetChargeLimit(limit))) => {
                if let Err(error) = set_charge_limit(limit).await {
                    eprintln!("power: set charge limit: {error:#}");
                }
                settled = true;
            }
            Wake::Command(_) | Wake::Refresh => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(value: impl Into<Value<'static>>) -> OwnedValue {
        value.into().try_to_owned().unwrap()
    }

    /// Not part of CI: prints how often UPower/power-daemon actually signal.
    /// `cargo test -p clarion-shell -- --ignored power_signal_rate --nocapture`
    #[test]
    #[ignore]
    fn power_signal_rate() {
        use futures::StreamExt as _;
        crate::services::runtime::block_on(async {
            let connection = zbus::Connection::system().await.unwrap();
            let mut streams = Vec::new();
            for sender in [UPOWER, PROFILES[0].0, PROFILES[1].0] {
                match crate::services::actor::signals_from(&connection, sender).await {
                    Ok(stream) => streams.push(
                        stream
                            .filter_map(move |message| async move {
                                message.ok().map(|message| (sender, message))
                            })
                            .boxed(),
                    ),
                    Err(error) => println!("{sender}: subscribe failed: {error}"),
                }
            }
            let mut all = futures::stream::select_all(streams);
            let mut count = 0;
            let start = std::time::Instant::now();
            while start.elapsed() < Duration::from_secs(10) {
                if let Some((sender, message)) = crate::services::runtime::timeout(
                    Duration::from_millis(500),
                    all.next(),
                )
                .await
                .flatten()
                {
                    count += 1;
                    println!(
                        "{sender} {} {}::{}",
                        message.header().path().map(|p| p.to_string()).unwrap_or_default(),
                        message.header().interface().map(|i| i.to_string()).unwrap_or_default(),
                        message.header().member().map(|m| m.to_string()).unwrap_or_default(),
                    );
                }
            }
            println!(
                "power signals: {count} in {:?} ({:.2}/s)",
                start.elapsed(),
                f64::from(count) / start.elapsed().as_secs_f64()
            );
        });
    }

    #[test]
    fn upower_state_maps_to_the_ui_status() {
        assert_eq!(status_from(1), BatteryStatus::Charging);
        assert_eq!(status_from(2), BatteryStatus::Discharging);
        assert_eq!(status_from(4), BatteryStatus::Full);
        assert_eq!(status_from(99), BatteryStatus::Unknown);
    }

    #[test]
    fn device_state_reads_percentage_status_and_health() {
        let mut map = HashMap::new();
        map.insert("Type".into(), value(2u32));
        map.insert("IsPresent".into(), value(true));
        map.insert("Percentage".into(), value(81.0f64));
        map.insert("State".into(), value(2u32));
        map.insert("EnergyFull".into(), value(45.0f64));
        map.insert("EnergyFullDesign".into(), value(50.0f64));
        let (percent, status, health) = device_state(&map).unwrap();
        assert!((percent - 0.81).abs() < 1e-6);
        assert_eq!(status, BatteryStatus::Discharging);
        assert!((health.unwrap() - 0.9).abs() < 1e-6);
    }

    #[test]
    fn charge_limit_requires_upower_support() {
        let mut map = HashMap::new();
        map.insert("ChargeThresholdSupported".into(), value(true));
        map.insert("ChargeThresholdEnd".into(), value(80u32));
        assert_eq!(charge_limit(&map), Some(0.8));
        map.insert("ChargeThresholdSupported".into(), value(false));
        assert_eq!(charge_limit(&map), None);
    }
}
