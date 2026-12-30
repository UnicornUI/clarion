//! System-state types shared by the service actors and the UI.
//!
//! The UI keeps one merged [`SystemSnapshot`]; actors emit domain patches.
//! These definitions moved out of `backend.rs` in the system-service cut-over.

use crate::power::PowerProfile;
use crate::system_info::SystemFacts;

/// The merged view the Bar, Control Center, notification center and Dock read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemSnapshot {
    pub volume: Option<f64>,
    pub muted: bool,
    pub brightness: Option<f64>,
    /// The averaged charge of the machine's system batteries, 0–1.
    pub battery: Option<f64>,
    /// What the batteries are doing, before the charge level folds in.
    pub battery_status: BatteryStatus,
    /// Full-charge capacity divided by design capacity.
    pub battery_health: Option<f64>,
    /// Mains present.
    pub ac_online: bool,
    /// The active platform power profile, when the machine exposes one.
    pub power_profile: Option<PowerProfile>,
    /// The profiles this machine advertises, in canonical order.
    pub power_profiles: Vec<PowerProfile>,
    pub trash_full: bool,
    pub clock: String,
    pub date: String,
    /// The local calendar day for the notification center's month grid.
    pub today: Option<chrono::NaiveDate>,
    /// Machine facts for the About card.
    pub facts: SystemFacts,
    /// The active MPRIS player's metadata.
    pub media: Option<Box<MediaSnapshot>>,
    /// The active network/Bluetooth connection.
    pub network: Box<NetworkSnapshot>,
}

/// The two connectivity rows at the top of the Control Center.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkSnapshot {
    pub network: Option<String>,
    pub wireless: bool,
    pub bluetooth: Option<String>,
}

/// What the Control Center's media card shows.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSnapshot {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub position: Option<f64>,
    pub length: Option<f64>,
    pub art_png: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaControl {
    PlayPause,
    Next,
    Previous,
}

/// The kernel's `POWER_SUPPLY_STATUS`, reduced to what the UI uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BatteryStatus {
    #[default]
    Unknown,
    Charging,
    Discharging,
    NotCharging,
    Full,
}

/// A domain patch. Each actor emits only its own variant.
#[derive(Clone, Debug, PartialEq)]
pub enum SystemUpdate {
    Power(PowerState),
    Network(NetworkState),
    Bluetooth(BluetoothState),
    Media(MediaState),
    Audio(AudioState),
    Backlight(BacklightState),
    Clock(ClockState),
    Trash(bool),
    Facts(SystemFacts),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PowerState {
    pub battery: Option<f64>,
    pub status: BatteryStatus,
    pub health: Option<f64>,
    pub ac_online: bool,
    pub profile: Option<PowerProfile>,
    pub profiles: Vec<PowerProfile>,
    /// The charge ceiling, 0–1; lives on `Host`, not the snapshot.
    pub charge_limit: Option<f64>,
    /// True for the read-back that immediately follows a user request.
    pub settled: bool,
    pub available: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetworkState {
    pub network: Option<String>,
    pub wireless: bool,
    pub available: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BluetoothState {
    pub bluetooth: Option<String>,
    pub available: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaState {
    pub media: Option<Box<MediaSnapshot>>,
    pub available: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioState {
    pub volume: Option<f64>,
    pub muted: bool,
    pub available: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BacklightState {
    pub brightness: Option<f64>,
    pub available: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClockState {
    pub clock: String,
    pub date: String,
    pub today: Option<chrono::NaiveDate>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AudioCommand {
    SetVolume(f64),
    SetMuted(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PowerCommand {
    SetProfile(PowerProfile),
    SetChargeLimit(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub enum BacklightCommand {
    Set { output: String, value: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrashCommand {
    Empty,
}

/// The one command path for system state.
#[derive(Clone, Debug, PartialEq)]
pub enum SystemCommand {
    Audio(AudioCommand),
    Power(PowerCommand),
    Media(MediaControl),
    Backlight(BacklightCommand),
    Trash(TrashCommand),
    Facts,
    #[allow(dead_code)] // used by Plan 2/3 interest-aware actors
    SetInterest { media: bool, network: bool },
    SetClockSeconds(bool),
    Shutdown,
}

/// Applies one domain patch to the merged snapshot; returns whether it changed.
pub fn apply(snapshot: &mut SystemSnapshot, update: SystemUpdate) -> bool {
    let before = snapshot.clone();
    match update {
        SystemUpdate::Power(power) => {
            snapshot.battery = power.battery;
            snapshot.battery_status = power.status;
            snapshot.battery_health = power.health;
            snapshot.ac_online = power.ac_online;
            snapshot.power_profile = power.profile;
            snapshot.power_profiles = power.profiles;
            // charge_limit belongs to Host, not the snapshot.
        }
        SystemUpdate::Network(network) => {
            snapshot.network.network = network.network;
            snapshot.network.wireless = network.wireless;
        }
        SystemUpdate::Bluetooth(bluetooth) => {
            snapshot.network.bluetooth = bluetooth.bluetooth;
        }
        SystemUpdate::Media(media) => snapshot.media = media.media,
        SystemUpdate::Audio(audio) => {
            snapshot.volume = audio.volume;
            snapshot.muted = audio.muted;
        }
        SystemUpdate::Backlight(backlight) => snapshot.brightness = backlight.brightness,
        SystemUpdate::Clock(clock) => {
            snapshot.clock = clock.clock;
            snapshot.date = clock.date;
            snapshot.today = clock.today;
        }
        SystemUpdate::Trash(full) => snapshot.trash_full = full,
        SystemUpdate::Facts(facts) => snapshot.facts = facts,
    }
    *snapshot != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_and_backlight_updates_patch_the_snapshot() {
        let mut snapshot = SystemSnapshot::default();
        assert!(apply(
            &mut snapshot,
            SystemUpdate::Audio(AudioState {
                volume: Some(0.4),
                muted: true,
                available: true,
            })
        ));
        assert_eq!(snapshot.volume, Some(0.4));
        assert!(snapshot.muted);
        assert!(apply(
            &mut snapshot,
            SystemUpdate::Backlight(BacklightState {
                brightness: Some(0.7),
                available: true,
            })
        ));
        assert_eq!(snapshot.brightness, Some(0.7));
        assert!(!apply(
            &mut snapshot,
            SystemUpdate::Backlight(BacklightState {
                brightness: Some(0.7),
                available: true,
            })
        ));
    }

    #[test]
    fn power_and_connectivity_updates_merge_into_the_existing_shape() {
        let mut snapshot = SystemSnapshot::default();
        apply(
            &mut snapshot,
            SystemUpdate::Power(PowerState {
                battery: Some(0.5),
                ac_online: true,
                profile: None,
                profiles: vec![],
                charge_limit: Some(0.8),
                ..Default::default()
            }),
        );
        assert_eq!(snapshot.battery, Some(0.5));
        assert!(snapshot.ac_online);
        apply(
            &mut snapshot,
            SystemUpdate::Network(NetworkState {
                network: Some("wifi".into()),
                wireless: true,
                available: true,
            }),
        );
        apply(
            &mut snapshot,
            SystemUpdate::Bluetooth(BluetoothState {
                bluetooth: Some("耳机".into()),
                available: true,
            }),
        );
        assert_eq!(snapshot.network.network.as_deref(), Some("wifi"));
        assert!(snapshot.network.wireless);
        assert_eq!(snapshot.network.bluetooth.as_deref(), Some("耳机"));
    }

    #[test]
    fn clock_and_facts_updates_patch_the_snapshot() {
        let mut snapshot = SystemSnapshot::default();
        apply(
            &mut snapshot,
            SystemUpdate::Clock(ClockState {
                clock: "12:34".into(),
                date: "12月30日 周三".into(),
                today: None,
            }),
        );
        assert_eq!(snapshot.clock, "12:34");
        let facts = SystemFacts::default();
        apply(&mut snapshot, SystemUpdate::Facts(facts.clone()));
        assert_eq!(snapshot.facts, facts);
    }
}
