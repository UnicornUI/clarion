//! System queries and actions reached through the shell command socket.

use std::time::Instant;

use gpui::Context;
use serde_json::{json, Value};

use super::{Host, OsdKind, SystemAction};
use crate::backend;
use crate::power::PowerProfile;
use crate::services;
use crate::services::system::{
    AudioCommand, BacklightCommand, MediaControl, PowerCommand, SystemCommand, TrashCommand,
};
use crate::shell_commands::{self, ArgValue, CommandId, ParsedCommand};

impl Host {
    fn current_brightness(&self) -> Option<f64> {
        let output = self.active_output();
        self.desktop
            .outputs
            .get(&output)
            .filter(|output| output.hdr_active)
            .and_then(|output| output.hdr_brightness)
            .map(|value| f64::from(value) / 100.)
            .or(self.system.brightness)
    }

    fn send_system_command(&mut self, command: SystemCommand) -> Result<(), Value> {
        if self
            .service
            .try_send(services::Command::System(command))
        {
            Ok(())
        } else {
            Err(shell_commands::api_error(
                "service-unavailable",
                "系统服务不可用",
            ))
        }
    }

    fn send_session_action(&mut self, action: SystemAction) -> Result<(), Value> {
        self.backend
            .send(backend::Command::System(action))
            .map_err(|error| {
                shell_commands::api_error(
                    "backend-unavailable",
                    format!("桌面命令队列不可用：{error:#}"),
                )
            })
    }

    pub(crate) fn shell_command(
        &mut self,
        command: &ParsedCommand,
        cx: &mut Context<Self>,
    ) -> Value {
        match command.id {
            CommandId::State => json!({
                "ok": true,
                "state": shell_commands::state_payload(
                    &self.system,
                    self.battery_charge_limit,
                    self.current_brightness(),
                ),
            }),
            CommandId::VolumeGet => json!({
                "ok": true,
                "volume": shell_commands::volume_json(self.system.volume, self.system.muted),
            }),
            CommandId::VolumeSet => {
                let Some(ArgValue::Number(percent)) = command.args.first() else {
                    return shell_commands::api_error("invalid-arguments", "缺少音量百分比");
                };
                if self.system.volume.is_none() {
                    return shell_commands::api_error("unavailable", "音频服务不可用");
                }
                let value = percent.clamp(0., 100.) / 100.;
                let previous = self.system.volume;
                self.system.volume = Some(value);
                if let Err(error) = self.send_system_command(SystemCommand::Audio(
                    AudioCommand::SetVolume(value),
                )) {
                    self.system.volume = previous;
                    return error;
                }
                self.show_osd(OsdKind::Volume, value, self.system.muted, cx);
                json!({
                    "ok": true,
                    "action": command.name,
                    "accepted": true,
                    "volume": shell_commands::volume_json(self.system.volume, self.system.muted),
                })
            }
            CommandId::VolumeMute | CommandId::VolumeUnmute | CommandId::VolumeToggle => {
                if self.system.volume.is_none() {
                    return shell_commands::api_error("unavailable", "音频服务不可用");
                }
                let muted = match command.id {
                    CommandId::VolumeMute => true,
                    CommandId::VolumeUnmute => false,
                    _ => !self.system.muted,
                };
                let previous = self.system.muted;
                self.system.muted = muted;
                if let Err(error) = self.send_system_command(SystemCommand::Audio(
                    AudioCommand::SetMuted(muted),
                )) {
                    self.system.muted = previous;
                    return error;
                }
                self.show_osd(
                    OsdKind::Volume,
                    self.system.volume.unwrap_or(0.),
                    muted,
                    cx,
                );
                json!({
                    "ok": true,
                    "action": command.name,
                    "accepted": true,
                    "volume": shell_commands::volume_json(self.system.volume, self.system.muted),
                })
            }
            CommandId::BrightnessGet => json!({
                "ok": true,
                "brightness": shell_commands::brightness_json(self.current_brightness()),
            }),
            CommandId::BrightnessSet => {
                let Some(ArgValue::Number(percent)) = command.args.first() else {
                    return shell_commands::api_error("invalid-arguments", "缺少亮度百分比");
                };
                let output = self.active_output();
                if output.is_empty() || self.current_brightness().is_none() {
                    return shell_commands::api_error("unavailable", "显示器亮度不可用");
                }
                let value = percent.clamp(0., 100.) / 100.;
                let previous = self.system.brightness;
                self.system.brightness = Some(value);
                if let Err(error) = self.send_system_command(SystemCommand::Backlight(
                    BacklightCommand::Set {
                        output,
                        value,
                    },
                )) {
                    self.system.brightness = previous;
                    return error;
                }
                self.show_osd(OsdKind::Brightness, value, false, cx);
                json!({
                    "ok": true,
                    "action": command.name,
                    "accepted": true,
                    "brightness": shell_commands::brightness_json(self.current_brightness()),
                })
            }
            CommandId::MediaGet => json!({
                "ok": true,
                "media": shell_commands::media_json(self.system.media.as_deref()),
            }),
            CommandId::MediaPlayPause | CommandId::MediaNext | CommandId::MediaPrevious => {
                if self.system.media.is_none() {
                    return shell_commands::api_error("unavailable", "当前没有媒体播放器");
                }
                let control = match command.id {
                    CommandId::MediaPlayPause => MediaControl::PlayPause,
                    CommandId::MediaNext => MediaControl::Next,
                    _ => MediaControl::Previous,
                };
                if let Err(error) =
                    self.send_system_command(SystemCommand::Media(control))
                {
                    return error;
                }
                json!({
                    "ok": true,
                    "action": command.name,
                    "accepted": true,
                    "media": shell_commands::media_json(self.system.media.as_deref()),
                })
            }
            CommandId::PowerGet => json!({
                "ok": true,
                "power": shell_commands::power_json(&self.system, self.battery_charge_limit),
            }),
            CommandId::PowerProfile => {
                let Some(ArgValue::Choice(choice)) = command.args.first() else {
                    return shell_commands::api_error("invalid-arguments", "缺少电源模式");
                };
                let Some(profile) = PowerProfile::from_name(choice) else {
                    return shell_commands::api_error("invalid-choice", "未知电源模式");
                };
                if self.system.power_profiles.is_empty() {
                    return shell_commands::api_error("unavailable", "电源模式不可用");
                }
                if !self.system.power_profiles.contains(&profile) {
                    return shell_commands::api_error(
                        "unavailable",
                        "当前系统不支持该电源模式",
                    );
                }
                if self.power_profile_pending.is_some() {
                    return shell_commands::api_error("busy", "电源模式切换尚未完成");
                }
                if self.system.power_profile != Some(profile) {
                    self.power_profile_pending = Some(profile);
                    if let Err(error) = self.send_system_command(SystemCommand::Power(
                        PowerCommand::SetProfile(profile),
                    )) {
                        self.power_profile_pending = None;
                        return error;
                    }
                }
                json!({
                    "ok": true,
                    "action": command.name,
                    "accepted": true,
                    "pending": self.power_profile_pending.is_some(),
                    "power": shell_commands::power_json(&self.system, self.battery_charge_limit),
                })
            }
            CommandId::PowerChargeLimit => {
                let Some(ArgValue::Integer(percent)) = command.args.first() else {
                    return shell_commands::api_error("invalid-arguments", "缺少充电上限");
                };
                if self.battery_charge_limit.is_none() {
                    return shell_commands::api_error(
                        "unavailable",
                        "当前系统不支持电池充电阈值调节",
                    );
                }
                let limit = (*percent).clamp(50, 100) as u8;
                let previous = self.battery_charge_limit;
                self.battery_charge_limit = Some(f64::from(limit) / 100.);
                if let Err(error) = self.send_system_command(SystemCommand::Power(
                    PowerCommand::SetChargeLimit(limit),
                )) {
                    self.battery_charge_limit = previous;
                    return error;
                }
                json!({
                    "ok": true,
                    "action": command.name,
                    "accepted": true,
                    "power": shell_commands::power_json(&self.system, self.battery_charge_limit),
                })
            }
            CommandId::PowerLock
            | CommandId::PowerLogout
            | CommandId::PowerSuspend
            | CommandId::PowerReboot
            | CommandId::PowerShutdown => {
                let action = match command.id {
                    CommandId::PowerLock => SystemAction::Lock,
                    CommandId::PowerLogout => SystemAction::Logout,
                    CommandId::PowerSuspend => SystemAction::Suspend,
                    CommandId::PowerReboot => SystemAction::Reboot,
                    _ => SystemAction::Shutdown,
                };
                if let Err(error) = self.send_session_action(action) {
                    return error;
                }
                json!({
                    "ok": true,
                    "action": command.name,
                    "accepted": true,
                })
            }
            CommandId::TrashGet => json!({
                "ok": true,
                "trash": shell_commands::trash_json(self.system.trash_full),
            }),
            CommandId::TrashEmpty => {
                if let Err(error) = self.send_system_command(SystemCommand::Trash(
                    TrashCommand::Empty,
                )) {
                    return error;
                }
                json!({
                    "ok": true,
                    "action": command.name,
                    "accepted": true,
                    "trash": shell_commands::trash_json(self.system.trash_full),
                })
            }
            CommandId::FactsGet => json!({
                "ok": true,
                "facts": shell_commands::facts_json(&self.system.facts),
            }),
            CommandId::FactsRefresh => {
                if let Err(error) =
                    self.send_system_command(SystemCommand::Facts)
                {
                    return error;
                }
                json!({
                    "ok": true,
                    "action": command.name,
                    "accepted": true,
                    "facts": shell_commands::facts_json(&self.system.facts),
                })
            }
            CommandId::Watchdog => {
                let age = Instant::now()
                    .saturating_duration_since(self.last_tick)
                    .as_secs_f64()
                    * 1000.;
                json!({
                    "ok": true,
                    "alive": true,
                    "last_tick_age_ms": age,
                })
            }
            CommandId::ConfigGet => {
                let Some(ArgValue::Text(path)) = command.args.first() else {
                    return shell_commands::api_error("invalid-arguments", "缺少偏好路径");
                };
                let preferences = match serde_json::to_value(&self.prefs) {
                    Ok(value) => value,
                    Err(error) => {
                        return shell_commands::api_error(
                            "invalid-preferences",
                            format!("无法序列化偏好：{error}"),
                        )
                    }
                };
                match shell_commands::config_get(&preferences, path) {
                    Ok(value) => json!({
                        "ok": true,
                        "path": path,
                        "value": value,
                    }),
                    Err(error) => error.json(),
                }
            }
            CommandId::ConfigSet => {
                let (Some(ArgValue::Text(path)), Some(ArgValue::Text(raw))) =
                    (command.args.first(), command.args.get(1))
                else {
                    return shell_commands::api_error("invalid-arguments", "缺少偏好路径或值");
                };
                let preferences = match serde_json::to_value(&self.prefs) {
                    Ok(value) => value,
                    Err(error) => {
                        return shell_commands::api_error(
                            "invalid-preferences",
                            format!("无法序列化偏好：{error}"),
                        )
                    }
                };
                let value = shell_commands::config_value(raw);
                let patch =
                    match shell_commands::config_patch(&preferences, path, value.clone()) {
                        Ok(patch) => patch,
                        Err(error) => return error.json(),
                    };
                match self.apply_preferences_patch(&patch, cx) {
                    Ok(changed) => {
                        let current = serde_json::to_value(&self.prefs)
                            .ok()
                            .and_then(|preferences| preferences.pointer(path).cloned())
                            .unwrap_or(value);
                        json!({
                            "ok": true,
                            "action": command.name,
                            "path": path,
                            "changed": changed,
                            "value": current,
                        })
                    }
                    Err(error) => shell_commands::api_error(
                        "invalid-value",
                        format!("偏好值无效：{error:#}"),
                    ),
                }
            }
            CommandId::Panel
            | CommandId::Frames
            | CommandId::Views
            | CommandId::Memory
            | CommandId::Catalog => shell_commands::api_error(
                "invalid-command",
                "该命令不经过界面处理",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use gpui::TestAppContext;

    use super::*;
    use crate::app::testing;
    use crate::app::SystemAction;
    use crate::backend;
    use crate::power::PowerProfile;
    use crate::services;
    use crate::services::system::{
        AudioCommand, BacklightCommand, MediaControl, MediaSnapshot, PowerCommand, SystemCommand,
        TrashCommand,
    };

    fn parse(line: &str) -> ParsedCommand {
        crate::shell_commands::parse_command(line).unwrap()
    }

    fn workspace(output: &str) -> clarion_ipc::Workspace {
        clarion_ipc::Workspace {
            id: 1,
            idx: 1,
            name: None,
            output: Some(output.into()),
            is_urgent: false,
            is_active: true,
            is_focused: true,
            active_window_id: None,
        }
    }

    fn assert_volume(command: services::Command, expected: f64) {
        match command {
            services::Command::System(SystemCommand::Audio(AudioCommand::SetVolume(value))) => {
                assert!((value - expected).abs() < 1e-6, "{value} != {expected}");
            }
            other => panic!("unexpected service command: {other:?}"),
        }
    }

    #[gpui::test]
    fn config_commands_get_set_and_reject_invalid_preferences(cx: &mut TestAppContext) {
        let host = cx.update(|cx| testing::test_host(cx, Default::default(), HashMap::new()));
        host.update(cx, |host, cx| {
            let watchdog = host.shell_command(&parse("watchdog"), cx);
            assert_eq!(watchdog["ok"], true);
            assert_eq!(watchdog["alive"], true);
            let get = host.shell_command(&parse("config get /theme"), cx);
            assert_eq!(get["ok"], true);
            assert_eq!(get["value"], "dark");
            let missing = host.shell_command(&parse("config get /spin"), cx);
            assert_eq!(missing["ok"], false);
            assert_eq!(missing["error"]["code"], "path-not-found");
            let invalid_path = host.shell_command(&parse("config get theme"), cx);
            assert_eq!(invalid_path["error"]["code"], "invalid-path");
            let set = host.shell_command(&parse("config set /theme light"), cx);
            assert_eq!(set["ok"], true);
            assert_eq!(set["value"], "light");
            assert_eq!(host.prefs.theme, "light");
            let invalid = host.shell_command(&parse("config set /dock_size 999"), cx);
            assert_eq!(invalid["ok"], false);
            assert_eq!(invalid["error"]["code"], "invalid-value");
            assert_eq!(host.prefs.dock_size, crate::preferences::Preferences::default().dock_size);
            let wallpaper =
                host.shell_command(&parse("config set /wallpaper_dir /tmp/walls"), cx);
            assert_eq!(wallpaper["ok"], true);
            assert_eq!(host.prefs.wallpaper_dir, "/tmp/walls");
        });
    }

    #[gpui::test]
    fn state_queries_return_the_live_snapshot(cx: &mut TestAppContext) {
        let host = cx.update(|cx| testing::test_host(cx, Default::default(), HashMap::new()));
        host.update(cx, |host, cx| {
            host.system.volume = Some(0.4);
            host.system.muted = true;
            host.system.brightness = Some(0.7);
            host.system.battery = Some(0.75);
            host.system.battery_status = crate::services::system::BatteryStatus::Discharging;
            host.system.battery_health = Some(0.92);
            host.system.power_profile = Some(PowerProfile::Balanced);
            host.system.power_profiles = PowerProfile::ALL.to_vec();
            host.battery_charge_limit = Some(0.8);
            host.system.trash_full = true;
            host.system.facts.model = "Blade".into();
            host.system.media = Some(Box::new(MediaSnapshot {
                title: "Song".into(),
                artist: "Artist".into(),
                playing: true,
                position: Some(12.0),
                length: Some(180.0),
                art_png: Some(vec![1, 2, 3]),
            }));

            let state = host.shell_command(&parse("state"), cx);
            assert_eq!(state["ok"], true);
            assert_eq!(state["state"]["volume"]["percent"], 40.0);
            assert_eq!(state["state"]["volume"]["muted"], true);
            assert_eq!(state["state"]["brightness"]["percent"], 70.0);
            assert_eq!(state["state"]["media"]["has_art"], true);
            assert!(state["state"]["media"].get("art_png").is_none());
            assert_eq!(state["state"]["power"]["battery_percent"], 75.0);
            assert_eq!(state["state"]["power"]["charge_limit_percent"], 80);
            assert_eq!(state["state"]["power"]["profile"], "balanced");
            assert_eq!(state["state"]["trash"]["full"], true);
            assert_eq!(state["state"]["facts"]["model"], "Blade");

            let volume = host.shell_command(&parse("volume get"), cx);
            assert_eq!(volume["volume"]["percent"], 40.0);
            let power = host.shell_command(&parse("power get"), cx);
            assert_eq!(power["power"]["battery_percent"], 75.0);
            let media = host.shell_command(&parse("media"), cx);
            assert_eq!(media["media"]["title"], "Song");
            let trash = host.shell_command(&parse("trash"), cx);
            assert_eq!(trash["trash"]["full"], true);
            let facts = host.shell_command(&parse("facts"), cx);
            assert_eq!(facts["facts"]["model"], "Blade");
        });
    }

    #[gpui::test]
    fn volume_actions_update_optimistically_and_use_the_system_service(
        cx: &mut TestAppContext,
    ) {
        let host = cx.update(|cx| testing::test_host(cx, Default::default(), HashMap::new()));
        let commands = cx.update(|cx| testing::capture_service(&host, cx));
        host.update(cx, |host, cx| {
            host.system.volume = Some(0.25);
            host.system.muted = false;

            let response = host.shell_command(&parse("volume set 40"), cx);
            assert_eq!(response["ok"], true);
            assert_eq!(response["volume"]["percent"], 40.0);
            assert_eq!(host.system.volume, Some(0.4));
            assert_volume(commands.try_recv().unwrap(), 0.4);

            let response = host.shell_command(&parse("volume mute"), cx);
            assert_eq!(response["volume"]["muted"], true);
            assert!(host.system.muted);
            assert!(matches!(
                commands.try_recv().unwrap(),
                services::Command::System(SystemCommand::Audio(AudioCommand::SetMuted(true)))
            ));

            let response = host.shell_command(&parse("volume toggle"), cx);
            assert_eq!(response["volume"]["muted"], false);
            assert!(!host.system.muted);
            assert!(matches!(
                commands.try_recv().unwrap(),
                services::Command::System(SystemCommand::Audio(AudioCommand::SetMuted(false)))
            ));

            let response = host.shell_command(&parse("volume unmute"), cx);
            assert_eq!(response["ok"], true);
            assert_eq!(response["volume"]["muted"], false);
            assert!(matches!(
                commands.try_recv().unwrap(),
                services::Command::System(SystemCommand::Audio(AudioCommand::SetMuted(false)))
            ));

            host.system.volume = None;
            let response = host.shell_command(&parse("volume set 50"), cx);
            assert_eq!(response["ok"], false);
            assert_eq!(response["error"]["code"], "unavailable");
            assert!(commands.try_recv().is_err());
        });
    }

    #[gpui::test]
    fn brightness_actions_target_the_active_output(cx: &mut TestAppContext) {
        let host = cx.update(|cx| testing::test_host(cx, Default::default(), HashMap::new()));
        let commands = cx.update(|cx| testing::capture_service(&host, cx));
        host.update(cx, |host, cx| {
            host.desktop.workspaces = vec![workspace("eDP-1")];
            host.system.brightness = Some(0.5);

            let response = host.shell_command(&parse("brightness set 80"), cx);
            assert_eq!(response["ok"], true);
            assert_eq!(response["brightness"]["percent"], 80.0);
            assert_eq!(host.system.brightness, Some(0.8));
            match commands.try_recv().unwrap() {
                services::Command::System(SystemCommand::Backlight(BacklightCommand::Set {
                    output,
                    value,
                })) => {
                    assert_eq!(output, "eDP-1");
                    assert!((value - 0.8).abs() < 1e-6);
                }
                other => panic!("unexpected service command: {other:?}"),
            }
            assert!(host.osd.is_some());

            host.system.brightness = None;
            let response = host.shell_command(&parse("brightness set 30"), cx);
            assert_eq!(response["ok"], false);
            assert_eq!(response["error"]["code"], "unavailable");
            assert!(commands.try_recv().is_err());
        });
    }

    #[gpui::test]
    fn media_queries_and_transport_actions_respect_availability(cx: &mut TestAppContext) {
        let host = cx.update(|cx| testing::test_host(cx, Default::default(), HashMap::new()));
        let commands = cx.update(|cx| testing::capture_service(&host, cx));
        host.update(cx, |host, cx| {
            let unavailable = host.shell_command(&parse("media next"), cx);
            assert_eq!(unavailable["ok"], false);
            assert_eq!(unavailable["error"]["code"], "unavailable");

            host.system.media = Some(Box::new(MediaSnapshot {
                title: "Song".into(),
                artist: "Artist".into(),
                playing: false,
                position: None,
                length: Some(120.0),
                art_png: Some(vec![9, 8]),
            }));
            let media = host.shell_command(&parse("media get"), cx);
            assert_eq!(media["media"]["title"], "Song");
            assert_eq!(media["media"]["has_art"], true);
            assert_eq!(media["media"]["length"], 120.0);

            for (line, expected) in [
                ("media play-pause", MediaControl::PlayPause),
                ("media next", MediaControl::Next),
                ("media previous", MediaControl::Previous),
            ] {
                let response = host.shell_command(&parse(line), cx);
                assert_eq!(response["ok"], true);
                assert!(matches!(
                    commands.try_recv().unwrap(),
                    services::Command::System(SystemCommand::Media(control)) if control == expected
                ));
            }
        });
    }

    #[gpui::test]
    fn power_actions_track_pending_profiles_and_charge_limits(cx: &mut TestAppContext) {
        let host = cx.update(|cx| testing::test_host(cx, Default::default(), HashMap::new()));
        let commands = cx.update(|cx| testing::capture_service(&host, cx));
        let backend = cx.update(|cx| testing::capture_backend(&host, cx));
        host.update(cx, |host, cx| {
            host.system.battery = Some(0.6);
            host.system.power_profile = Some(PowerProfile::Balanced);
            host.system.power_profiles = PowerProfile::ALL.to_vec();
            host.battery_charge_limit = Some(0.8);

            let response = host.shell_command(&parse("power profile performance"), cx);
            assert_eq!(response["ok"], true);
            assert_eq!(response["pending"], true);
            assert_eq!(
                host.power_profile_pending,
                Some(PowerProfile::Performance)
            );
            assert!(matches!(
                commands.try_recv().unwrap(),
                services::Command::System(SystemCommand::Power(PowerCommand::SetProfile(
                    PowerProfile::Performance
                )))
            ));
            let busy = host.shell_command(&parse("power profile power-saver"), cx);
            assert_eq!(busy["ok"], false);
            assert_eq!(busy["error"]["code"], "busy");

            let response = host.shell_command(&parse("power charge-limit 90"), cx);
            assert_eq!(response["ok"], true);
            assert_eq!(response["power"]["charge_limit_percent"], 90);
            assert_eq!(host.battery_charge_limit, Some(0.9));
            assert!(matches!(
                commands.try_recv().unwrap(),
                services::Command::System(SystemCommand::Power(PowerCommand::SetChargeLimit(
                    90
                )))
            ));

            host.battery_charge_limit = None;
            let unsupported = host.shell_command(&parse("power charge-limit 90"), cx);
            assert_eq!(unsupported["ok"], false);
            assert_eq!(unsupported["error"]["code"], "unavailable");

            let response = host.shell_command(&parse("power suspend"), cx);
            assert_eq!(response["ok"], true);
            assert!(matches!(
                backend.try_recv().unwrap(),
                backend::Command::System(SystemAction::Suspend)
            ));
        });
    }

    #[gpui::test]
    fn trash_facts_and_service_failures_use_json_errors(cx: &mut TestAppContext) {
        let host = cx.update(|cx| testing::test_host(cx, Default::default(), HashMap::new()));
        let commands = cx.update(|cx| testing::capture_service(&host, cx));
        host.update(cx, |host, cx| {
            host.system.facts.model = "Blade".into();
            host.system.trash_full = true;

            let response = host.shell_command(&parse("trash empty"), cx);
            assert_eq!(response["ok"], true);
            assert!(matches!(
                commands.try_recv().unwrap(),
                services::Command::System(SystemCommand::Trash(TrashCommand::Empty))
            ));
            let response = host.shell_command(&parse("facts refresh"), cx);
            assert_eq!(response["ok"], true);
            assert!(matches!(
                commands.try_recv().unwrap(),
                services::Command::System(SystemCommand::Facts)
            ));
            let facts = host.shell_command(&parse("facts get"), cx);
            assert_eq!(facts["facts"]["model"], "Blade");
        });

        drop(commands);
        host.update(cx, |host, cx| {
            let response = host.shell_command(&parse("trash empty"), cx);
            assert_eq!(response["ok"], false);
            assert_eq!(response["error"]["code"], "service-unavailable");
        });
    }
}
