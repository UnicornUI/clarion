//! Command catalog, parser and JSON views for the shell command socket.

use serde_json::{json, Value};

use crate::services::system::{
    BatteryStatus, MediaSnapshot, ResourcesState, SystemSnapshot,
};
use crate::system_info::SystemFacts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommandKind {
    Panel,
    Diagnostic,
    Catalog,
    Query,
    Action,
}

impl CommandKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Diagnostic => "diagnostic",
            Self::Catalog => "catalog",
            Self::Query => "query",
            Self::Action => "action",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommandId {
    Panel,
    Frames,
    Views,
    Memory,
    Catalog,
    Watchdog,
    ConfigGet,
    ConfigSet,
    State,
    VolumeGet,
    VolumeSet,
    VolumeMute,
    VolumeUnmute,
    VolumeToggle,
    BrightnessGet,
    BrightnessSet,
    MediaGet,
    MediaPlayPause,
    MediaNext,
    MediaPrevious,
    PowerGet,
    PowerProfile,
    PowerChargeLimit,
    PowerLock,
    PowerLogout,
    PowerSuspend,
    PowerReboot,
    PowerShutdown,
    TrashGet,
    TrashEmpty,
    FactsGet,
    FactsRefresh,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ArgType {
    Number { min: f64, max: f64 },
    Integer { min: i64, max: i64 },
    Choice { choices: &'static [&'static str] },
    Text,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ArgSpec {
    name: &'static str,
    kind: ArgType,
    summary: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CommandSpec {
    pub(crate) id: CommandId,
    pub(crate) name: &'static str,
    aliases: &'static [&'static str],
    pub(crate) kind: CommandKind,
    summary: &'static str,
    args: &'static [ArgSpec],
}

const PROFILE_CHOICES: &[&str] = &["power-saver", "balanced", "performance"];

const PERCENT: &[ArgSpec] = &[ArgSpec {
    name: "percent",
    kind: ArgType::Number {
        min: 0.0,
        max: 100.0,
    },
    summary: "百分比（0–100）",
}];

const PROFILE: &[ArgSpec] = &[ArgSpec {
    name: "profile",
    kind: ArgType::Choice {
        choices: PROFILE_CHOICES,
    },
    summary: "电源模式",
}];

const CHARGE_LIMIT: &[ArgSpec] = &[ArgSpec {
    name: "percent",
    kind: ArgType::Integer { min: 50, max: 100 },
    summary: "充电上限百分比（50–100）",
}];

const CONFIG_PATH: &[ArgSpec] = &[ArgSpec {
    name: "path",
    kind: ArgType::Text,
    summary: "以 / 开头的 JSON pointer",
}];

const CONFIG_SET: &[ArgSpec] = &[
    ArgSpec {
        name: "path",
        kind: ArgType::Text,
        summary: "以 / 开头的 JSON pointer",
    },
    ArgSpec {
        name: "value",
        kind: ArgType::Text,
        summary: "JSON 值（布尔/数字/数组）或裸字符串",
    },
];

const NO_ARGS: &[ArgSpec] = &[];

const PANEL_SPECS: &[(&str, &str)] = &[
    ("spotlight", "打开 Spotlight 搜索弹窗"),
    ("launcher", "按偏好打开启动台"),
    ("close", "关闭当前面板"),
    ("spaces", "切换工作区概览"),
    ("mission-control", "切换调度中心"),
    ("control-center", "打开控制中心"),
    ("quick-settings", "打开控制中心"),
    ("battery", "打开电池与电源面板"),
    ("notifications", "打开通知中心"),
    ("overview", "切换工作区概览"),
    ("clipboard", "打开剪贴板历史"),
    ("screenshot", "开始截图"),
    ("preferences", "打开系统设置"),
    ("wallpaper", "选择壁纸"),
    ("reload-icons", "重载图标主题"),
    ("reload", "重新扫描应用目录"),
];

macro_rules! panel_specs {
    () => {
        &[
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[0].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[0].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[1].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[1].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[2].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[2].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[3].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[3].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[4].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[4].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[5].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[5].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[6].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[6].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[7].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[7].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[8].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[8].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[9].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[9].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[10].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[10].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[11].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[11].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[12].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[12].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[13].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[13].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[14].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[14].1, args: NO_ARGS },
            CommandSpec { id: CommandId::Panel, name: PANEL_SPECS[15].0, aliases: &[], kind: CommandKind::Panel, summary: PANEL_SPECS[15].1, args: NO_ARGS },
        ]
    };
}

const PANEL_COMMANDS: &[CommandSpec] = panel_specs!();
const SYSTEM_COMMANDS: &[CommandSpec] = &[
    CommandSpec { id: CommandId::Frames, name: "frames", aliases: &["diagnostics frames"], kind: CommandKind::Diagnostic, summary: "读取帧与呈现诊断", args: NO_ARGS },
    CommandSpec { id: CommandId::Views, name: "views", aliases: &["diagnostics views"], kind: CommandKind::Diagnostic, summary: "按表面读取重绘与构建耗时诊断", args: NO_ARGS },
    CommandSpec { id: CommandId::Memory, name: "memory", aliases: &["diagnostics memory"], kind: CommandKind::Diagnostic, summary: "读取内存、表面与唤醒诊断", args: NO_ARGS },
    CommandSpec { id: CommandId::Catalog, name: "commands", aliases: &[], kind: CommandKind::Catalog, summary: "列出命令目录和参数结构", args: NO_ARGS },
    CommandSpec { id: CommandId::Watchdog, name: "watchdog", aliases: &["diagnostics watchdog"], kind: CommandKind::Query, summary: "确认 Shell 界面线程仍能响应", args: NO_ARGS },
    CommandSpec { id: CommandId::ConfigGet, name: "config get", aliases: &[], kind: CommandKind::Query, summary: "按 JSON pointer 读取桌面偏好项", args: CONFIG_PATH },
    CommandSpec { id: CommandId::ConfigSet, name: "config set", aliases: &[], kind: CommandKind::Action, summary: "按 JSON pointer 修改桌面偏好项", args: CONFIG_SET },
    CommandSpec { id: CommandId::State, name: "state", aliases: &[], kind: CommandKind::Query, summary: "读取合并后的系统状态", args: NO_ARGS },
    CommandSpec { id: CommandId::VolumeGet, name: "volume get", aliases: &["volume"], kind: CommandKind::Query, summary: "读取默认输出音量与静音状态", args: NO_ARGS },
    CommandSpec { id: CommandId::VolumeSet, name: "volume set", aliases: &[], kind: CommandKind::Action, summary: "设置默认输出音量", args: PERCENT },
    CommandSpec { id: CommandId::VolumeMute, name: "volume mute", aliases: &[], kind: CommandKind::Action, summary: "静音默认输出", args: NO_ARGS },
    CommandSpec { id: CommandId::VolumeUnmute, name: "volume unmute", aliases: &[], kind: CommandKind::Action, summary: "取消默认输出静音", args: NO_ARGS },
    CommandSpec { id: CommandId::VolumeToggle, name: "volume toggle", aliases: &[], kind: CommandKind::Action, summary: "切换默认输出静音", args: NO_ARGS },
    CommandSpec { id: CommandId::BrightnessGet, name: "brightness get", aliases: &["brightness"], kind: CommandKind::Query, summary: "读取当前输出亮度", args: NO_ARGS },
    CommandSpec { id: CommandId::BrightnessSet, name: "brightness set", aliases: &[], kind: CommandKind::Action, summary: "设置当前输出亮度", args: PERCENT },
    CommandSpec { id: CommandId::MediaGet, name: "media get", aliases: &["media"], kind: CommandKind::Query, summary: "读取当前媒体与播放状态", args: NO_ARGS },
    CommandSpec { id: CommandId::MediaPlayPause, name: "media play-pause", aliases: &[], kind: CommandKind::Action, summary: "切换媒体播放/暂停", args: NO_ARGS },
    CommandSpec { id: CommandId::MediaNext, name: "media next", aliases: &[], kind: CommandKind::Action, summary: "播放下一首媒体", args: NO_ARGS },
    CommandSpec { id: CommandId::MediaPrevious, name: "media previous", aliases: &[], kind: CommandKind::Action, summary: "播放上一首媒体", args: NO_ARGS },
    CommandSpec { id: CommandId::PowerGet, name: "power get", aliases: &["power"], kind: CommandKind::Query, summary: "读取电池、电源模式与充电上限", args: NO_ARGS },
    CommandSpec { id: CommandId::PowerProfile, name: "power profile", aliases: &[], kind: CommandKind::Action, summary: "切换电源模式", args: PROFILE },
    CommandSpec { id: CommandId::PowerChargeLimit, name: "power charge-limit", aliases: &[], kind: CommandKind::Action, summary: "设置电池充电上限", args: CHARGE_LIMIT },
    CommandSpec { id: CommandId::PowerLock, name: "power lock", aliases: &[], kind: CommandKind::Action, summary: "锁定当前会话", args: NO_ARGS },
    CommandSpec { id: CommandId::PowerLogout, name: "power logout", aliases: &[], kind: CommandKind::Action, summary: "结束当前会话", args: NO_ARGS },
    CommandSpec { id: CommandId::PowerSuspend, name: "power suspend", aliases: &["power sleep"], kind: CommandKind::Action, summary: "挂起系统", args: NO_ARGS },
    CommandSpec { id: CommandId::PowerReboot, name: "power reboot", aliases: &[], kind: CommandKind::Action, summary: "重启系统", args: NO_ARGS },
    CommandSpec { id: CommandId::PowerShutdown, name: "power shutdown", aliases: &[], kind: CommandKind::Action, summary: "关闭系统", args: NO_ARGS },
    CommandSpec { id: CommandId::TrashGet, name: "trash get", aliases: &["trash"], kind: CommandKind::Query, summary: "读取废纸篓是否有内容", args: NO_ARGS },
    CommandSpec { id: CommandId::TrashEmpty, name: "trash empty", aliases: &[], kind: CommandKind::Action, summary: "清空废纸篓", args: NO_ARGS },
    CommandSpec { id: CommandId::FactsGet, name: "facts get", aliases: &["facts"], kind: CommandKind::Query, summary: "读取机器与系统信息", args: NO_ARGS },
    CommandSpec { id: CommandId::FactsRefresh, name: "facts refresh", aliases: &[], kind: CommandKind::Action, summary: "重新采集机器信息", args: NO_ARGS },
];

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ArgValue {
    Number(f64),
    Integer(i64),
    Choice(&'static str),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParseError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

impl ParseError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn json(&self) -> Value {
        api_error(self.code, &self.message)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ParsedCommand {
    pub(crate) id: CommandId,
    pub(crate) name: &'static str,
    pub(crate) kind: CommandKind,
    pub(crate) args: Vec<ArgValue>,
}

fn all_commands() -> impl Iterator<Item = &'static CommandSpec> {
    PANEL_COMMANDS.iter().chain(SYSTEM_COMMANDS.iter())
}

fn usage(spec: &CommandSpec) -> String {
    let mut usage = spec.name.to_owned();
    for arg in spec.args {
        usage.push_str(" <");
        usage.push_str(arg.name);
        usage.push('>');
    }
    usage
}

pub(crate) fn catalog() -> Value {
    let commands: Vec<Value> = all_commands()
        .map(|spec| {
            let arguments: Vec<Value> = spec
                .args
                .iter()
                .map(|arg| match arg.kind {
                    ArgType::Number { min, max } => json!({
                        "name": arg.name,
                        "type": "number",
                        "min": min,
                        "max": max,
                        "summary": arg.summary,
                    }),
                    ArgType::Integer { min, max } => json!({
                        "name": arg.name,
                        "type": "integer",
                        "min": min,
                        "max": max,
                        "summary": arg.summary,
                    }),
                    ArgType::Choice { choices } => json!({
                        "name": arg.name,
                        "type": "choice",
                        "choices": choices,
                        "summary": arg.summary,
                    }),
                    ArgType::Text => json!({
                        "name": arg.name,
                        "type": "string",
                        "summary": arg.summary,
                    }),
                })
                .collect();
            json!({
                "name": spec.name,
                "aliases": spec.aliases,
                "kind": spec.kind.as_str(),
                "summary": spec.summary,
                "usage": usage(spec),
                "arguments": arguments,
            })
        })
        .collect();
    json!({"protocol": 1, "commands": commands})
}

fn parse_arg(spec: &CommandSpec, arg: &ArgSpec, token: &str) -> Result<ArgValue, ParseError> {
    match arg.kind {
        ArgType::Number { min, max } => {
            let value = token.parse::<f64>().map_err(|_| {
                ParseError::new(
                    "invalid-number",
                    format!("{} 的 {} 不是数字：{token}", spec.name, arg.name),
                )
            })?;
            if !value.is_finite() || value < min || value > max {
                return Err(ParseError::new(
                    "out-of-range",
                    format!("{} 的 {} 必须在 {min}–{max} 之间", spec.name, arg.name),
                ));
            }
            Ok(ArgValue::Number(value))
        }
        ArgType::Integer { min, max } => {
            let value = token.parse::<i64>().map_err(|_| {
                ParseError::new(
                    "invalid-number",
                    format!("{} 的 {} 不是整数：{token}", spec.name, arg.name),
                )
            })?;
            if value < min || value > max {
                return Err(ParseError::new(
                    "out-of-range",
                    format!("{} 的 {} 必须在 {min}–{max} 之间", spec.name, arg.name),
                ));
            }
            Ok(ArgValue::Integer(value))
        }
        ArgType::Choice { choices } => {
            let choice = choices
                .iter()
                .copied()
                .find(|choice| *choice == token)
                .ok_or_else(|| {
                    ParseError::new(
                        "invalid-choice",
                        format!(
                            "{} 的 {} 必须是 {} 之一",
                            spec.name,
                            arg.name,
                            choices.join("/")
                        ),
                    )
                })?;
            Ok(ArgValue::Choice(choice))
        }
        ArgType::Text => Ok(ArgValue::Text(token.to_owned())),
    }
}

pub(crate) fn parse_command(line: &str) -> Result<ParsedCommand, ParseError> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.is_empty() {
        return Err(ParseError::new("unknown-command", "缺少命令"));
    }
    let mut matched: Option<(&CommandSpec, usize)> = None;
    for spec in all_commands() {
        for variant in std::iter::once(spec.name).chain(spec.aliases.iter().copied()) {
            let words: Vec<&str> = variant.split_whitespace().collect();
            if tokens.len() >= words.len()
                && tokens.iter().zip(&words).all(|(token, word)| token == word)
                && matched.is_none_or(|(_, length)| words.len() > length)
            {
                matched = Some((spec, words.len()));
            }
        }
    }
    let Some((spec, consumed)) = matched else {
        return Err(ParseError::new(
            "unknown-command",
            format!("未知命令：{}", tokens[0]),
        ));
    };
    let rest = &tokens[consumed..];
    if rest.len() != spec.args.len() {
        return Err(ParseError::new(
            "invalid-arguments",
            format!("用法：{}", usage(spec)),
        ));
    }
    let args = spec
        .args
        .iter()
        .zip(rest)
        .map(|(arg, token)| parse_arg(spec, arg, token))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ParsedCommand {
        id: spec.id,
        name: spec.name,
        kind: spec.kind,
        args,
    })
}

pub(crate) fn api_error(code: &str, message: impl Into<String>) -> Value {
    json!({
        "ok": false,
        "error": {"code": code, "message": message.into()},
    })
}

fn percent(value: Option<f64>) -> Value {
    value
        .filter(|value| value.is_finite())
        .map(|value| json!(((value.clamp(0., 1.) * 1000.).round() / 10.)))
        .unwrap_or(Value::Null)
}

fn finite(value: Option<f64>) -> Value {
    value
        .filter(|value| value.is_finite())
        .map(Value::from)
        .unwrap_or(Value::Null)
}

pub(crate) fn volume_json(volume: Option<f64>, muted: bool) -> Value {
    json!({
        "available": volume.is_some_and(|value| value.is_finite()),
        "percent": percent(volume),
        "muted": muted,
    })
}

pub(crate) fn brightness_json(brightness: Option<f64>) -> Value {
    json!({
        "available": brightness.is_some_and(|value| value.is_finite()),
        "percent": percent(brightness),
    })
}

pub(crate) fn media_json(media: Option<&MediaSnapshot>) -> Value {
    let Some(media) = media else {
        return json!({"available": false});
    };
    json!({
        "available": true,
        "title": media.title,
        "artist": media.artist,
        "playing": media.playing,
        "position": finite(media.position),
        "length": finite(media.length),
        "has_art": media.art_png.is_some(),
    })
}

pub(crate) fn resources_json(resources: &ResourcesState) -> Value {
    let available = resources.available;
    let gpu = resources.gpu.as_ref().map(|gpu| {
        json!({
            "name": gpu.name,
            "percent": percent(gpu.utilization.map(f64::from)),
            "memory_used": gpu.memory_used,
            "memory_total": gpu.memory_total,
            "temperature_c": finite(gpu.temperature_c.map(f64::from)),
            "clock_mhz": gpu.clock_mhz,
        })
    });
    let disks: Vec<Value> = resources
        .disks
        .iter()
        .map(|disk| {
            json!({
                "mount": disk.mount,
                "fstype": disk.fstype,
                "used": disk.used,
                "total": disk.total,
            })
        })
        .collect();
    let top_apps: Vec<Value> = resources
        .top_apps
        .iter()
        .map(|app| {
            json!({
                "name": app.name,
                "count": app.count,
                "cpu_percent": percent(Some(f64::from(app.cpu))),
                "memory": app.memory,
            })
        })
        .collect();
    json!({
        "available": available,
        "cpu_percent": percent(available.then_some(f64::from(resources.cpu))),
        "memory_percent": percent(
            (available && resources.memory_total > 0)
                .then(|| f64::from(resources.memory_fraction()))
        ),
        "memory_used": resources.memory_used,
        "memory_total": resources.memory_total,
        "swap_used": resources.swap_used,
        "swap_total": resources.swap_total,
        "load": resources.load,
        "uptime_seconds": resources.uptime_secs,
        "cpu_freq_ghz": finite(resources.cpu_freq_ghz.map(f64::from)),
        "cpu_temp_c": finite(resources.cpu_temp_c.map(f64::from)),
        "gpu": gpu.unwrap_or(Value::Null),
        "disks": disks,
        "top_apps": top_apps,
    })
}

fn battery_status(status: BatteryStatus) -> &'static str {
    match status {
        BatteryStatus::Unknown => "unknown",
        BatteryStatus::Charging => "charging",
        BatteryStatus::Discharging => "discharging",
        BatteryStatus::NotCharging => "not-charging",
        BatteryStatus::Full => "full",
    }
}

pub(crate) fn power_json(snapshot: &SystemSnapshot, charge_limit: Option<f64>) -> Value {
    let profiles: Vec<&'static str> = snapshot
        .power_profiles
        .iter()
        .map(|profile| profile.id())
        .collect();
    json!({
        "available": snapshot.battery.is_some()
            || snapshot.ac_online
            || !profiles.is_empty()
            || charge_limit.is_some(),
        "battery_percent": percent(snapshot.battery),
        "battery_status": battery_status(snapshot.battery_status),
        "battery_health_percent": percent(snapshot.battery_health),
        "ac_online": snapshot.ac_online,
        "charge_limit_percent": charge_limit
            .filter(|value| value.is_finite())
            .map(|value| json!((value.clamp(0., 1.) * 100.).round() as i64))
            .unwrap_or(Value::Null),
        "profile": snapshot.power_profile.map(|profile| profile.id()),
        "profiles": profiles,
    })
}

pub(crate) fn trash_json(full: bool) -> Value {
    json!({"full": full})
}

pub(crate) fn facts_json(facts: &SystemFacts) -> Value {
    json!({
        "model": facts.model,
        "hostname": facts.hostname,
        "os_name": facts.os_name,
        "kernel": facts.kernel,
        "cpu": facts.cpu,
        "gpu": facts.gpu,
        "serial": facts.serial,
        "memory_total": facts.memory_total,
        "disk_total": facts.disk_total,
        "disk_free": facts.disk_free,
    })
}

pub(crate) fn state_payload(
    snapshot: &SystemSnapshot,
    charge_limit: Option<f64>,
    brightness: Option<f64>,
) -> Value {
    json!({
        "volume": volume_json(snapshot.volume, snapshot.muted),
        "brightness": brightness_json(brightness.or(snapshot.brightness)),
        "media": media_json(snapshot.media.as_deref()),
        "power": power_json(snapshot, charge_limit),
        "trash": trash_json(snapshot.trash_full),
        "facts": facts_json(&snapshot.facts),
        "resources": resources_json(&snapshot.resources),
        "network": {
            "network": snapshot.network.network,
            "wireless": snapshot.network.wireless,
            "bluetooth": snapshot.network.bluetooth,
        },
        "clock": {
            "time": snapshot.clock,
            "date": snapshot.date,
            "today": snapshot.today.map(|today| today.to_string()),
        },
    })
}

/// A config-set token is JSON when it parses as JSON, otherwise a bare string.
pub(crate) fn config_value(token: &str) -> Value {
    serde_json::from_str(token).unwrap_or_else(|_| Value::String(token.to_owned()))
}

fn pointer_tokens(path: &str) -> Result<Vec<String>, ParseError> {
    if !path.starts_with('/') {
        return Err(ParseError::new(
            "invalid-path",
            "偏好路径必须是以 / 开头的 JSON pointer",
        ));
    }
    Ok(path[1..]
        .split('/')
        .map(|token| token.replace("~1", "/").replace("~0", "~"))
        .collect())
}

pub(crate) fn config_get(preferences: &Value, path: &str) -> Result<Value, ParseError> {
    pointer_tokens(path)?;
    preferences
        .pointer(path)
        .cloned()
        .ok_or_else(|| ParseError::new("path-not-found", format!("偏好路径不存在：{path}")))
}

/// Resolves a pointer against `preferences` and returns the single top-level
/// patch object `Preferences::apply_patch` validates.
pub(crate) fn config_patch(
    preferences: &Value,
    path: &str,
    value: Value,
) -> Result<Value, ParseError> {
    let tokens = pointer_tokens(path)?;
    let Some((last, parents)) = tokens.split_last() else {
        return Err(ParseError::new("invalid-path", "偏好路径不能为空"));
    };
    let mut root = preferences.clone();
    let mut current = &mut root;
    for token in parents {
        current = match current {
            Value::Object(map) => map
                .get_mut(token)
                .ok_or_else(|| ParseError::new("path-not-found", format!("偏好路径不存在：{path}")))?,
            Value::Array(items) => {
                let index = token.parse::<usize>().map_err(|_| {
                    ParseError::new("path-not-found", format!("数组索引无效：{token}"))
                })?;
                items.get_mut(index).ok_or_else(|| {
                    ParseError::new("path-not-found", format!("偏好路径不存在：{path}"))
                })?
            }
            _ => {
                return Err(ParseError::new(
                    "path-not-found",
                    format!("偏好路径不存在：{path}"),
                ))
            }
        };
    }
    match current {
        Value::Object(map) => {
            if !map.contains_key(last) {
                return Err(ParseError::new(
                    "path-not-found",
                    format!("偏好路径不存在：{path}"),
                ));
            }
            map.insert(last.clone(), value);
        }
        Value::Array(items) => {
            let index = last.parse::<usize>().map_err(|_| {
                ParseError::new("path-not-found", format!("数组索引无效：{last}"))
            })?;
            let slot = items.get_mut(index).ok_or_else(|| {
                ParseError::new("path-not-found", format!("偏好路径不存在：{path}"))
            })?;
            *slot = value;
        }
        _ => {
            return Err(ParseError::new(
                "path-not-found",
                format!("偏好路径不存在：{path}"),
            ))
        }
    }
    let key = tokens[0].clone();
    let updated = root
        .get(&key)
        .cloned()
        .ok_or_else(|| ParseError::new("path-not-found", format!("偏好路径不存在：{path}")))?;
    let mut patch = serde_json::Map::new();
    patch.insert(key, updated);
    Ok(Value::Object(patch))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::PowerProfile;
    use crate::services::system::{
        BatteryStatus, GpuReading, MediaSnapshot, NetworkSnapshot, ResourcesState,
        SystemSnapshot,
    };
    use crate::system_info::SystemFacts;

    #[test]
    fn catalog_lists_panels_queries_actions_and_their_arguments() {
        let catalog = catalog();
        assert_eq!(catalog["protocol"], 1);
        let commands = catalog["commands"].as_array().unwrap();
        let names: Vec<_> = commands
            .iter()
            .map(|command| command["name"].as_str().unwrap())
            .collect();
        for expected in [
            "spotlight",
            "frames",
            "views",
            "commands",
            "state",
            "volume get",
            "volume set",
            "brightness set",
            "media play-pause",
            "power get",
            "power profile",
            "power charge-limit",
            "power suspend",
            "trash empty",
            "facts get",
            "facts refresh",
            "config get",
            "config set",
        ] {
            assert!(names.contains(&expected), "missing catalog entry {expected}");
        }
        let set = commands
            .iter()
            .find(|command| command["name"] == "volume set")
            .unwrap();
        assert_eq!(set["kind"], "action");
        assert_eq!(set["usage"], "volume set <percent>");
        assert_eq!(set["arguments"][0]["name"], "percent");
        assert_eq!(set["arguments"][0]["type"], "number");
        assert_eq!(set["arguments"][0]["min"], 0.0);
        assert_eq!(set["arguments"][0]["max"], 100.0);
        let profile = commands
            .iter()
            .find(|command| command["name"] == "power profile")
            .unwrap();
        assert_eq!(
            profile["arguments"][0]["choices"],
            serde_json::json!(["power-saver", "balanced", "performance"])
        );
    }

    #[test]
    fn every_catalog_entry_with_arguments_parses_to_its_own_id() {
        for spec in all_commands() {
            let mut line = spec.name.to_owned();
            for arg in spec.args {
                line.push(' ');
                line.push_str(match arg.kind {
                    ArgType::Number { .. } => "42",
                    ArgType::Integer { .. } => "80",
                    ArgType::Choice { choices } => choices[0],
                    ArgType::Text => "/theme",
                });
            }
            let parsed = parse_command(&line).unwrap_or_else(|error| {
                panic!("catalog entry {line:?} did not parse: {error:?}")
            });
            assert_eq!(parsed.id, spec.id, "{line}");
            assert_eq!(parsed.name, spec.name, "{line}");
        }
    }

    #[test]
    fn aliases_cover_bare_domains_and_legacy_diagnostics() {
        assert_eq!(parse_command("volume").unwrap().id, CommandId::VolumeGet);
        assert_eq!(
            parse_command("brightness").unwrap().id,
            CommandId::BrightnessGet
        );
        assert_eq!(parse_command("media").unwrap().id, CommandId::MediaGet);
        assert_eq!(parse_command("power").unwrap().id, CommandId::PowerGet);
        assert_eq!(parse_command("trash").unwrap().id, CommandId::TrashGet);
        assert_eq!(parse_command("facts").unwrap().id, CommandId::FactsGet);
        assert_eq!(
            parse_command("diagnostics frames").unwrap().id,
            CommandId::Frames
        );
        assert_eq!(
            parse_command("diagnostics memory").unwrap().id,
            CommandId::Memory
        );
        assert_eq!(
            parse_command("diagnostics views").unwrap().id,
            CommandId::Views
        );
        assert_eq!(
            parse_command("watchdog").unwrap().id,
            CommandId::Watchdog
        );
        assert_eq!(
            parse_command("diagnostics watchdog").unwrap().id,
            CommandId::Watchdog
        );
        assert_eq!(
            parse_command("config get /theme").unwrap().id,
            CommandId::ConfigGet
        );
        assert_eq!(
            parse_command("config set /theme light").unwrap().id,
            CommandId::ConfigSet
        );
        assert_eq!(
            parse_command("power sleep").unwrap().id,
            CommandId::PowerSuspend
        );
    }

    #[test]
    fn arguments_are_validated_before_reaching_the_ui() {
        let parsed = parse_command("volume set 42.5").unwrap();
        assert_eq!(parsed.args, vec![ArgValue::Number(42.5)]);
        assert_eq!(
            parse_command("volume set 101").unwrap_err().code,
            "out-of-range"
        );
        assert_eq!(
            parse_command("brightness set nope").unwrap_err().code,
            "invalid-number"
        );
        assert_eq!(
            parse_command("power charge-limit 80.5").unwrap_err().code,
            "invalid-number"
        );
        assert_eq!(
            parse_command("power charge-limit 49").unwrap_err().code,
            "out-of-range"
        );
        assert_eq!(
            parse_command("power profile turbo").unwrap_err().code,
            "invalid-choice"
        );
        assert_eq!(
            parse_command("volume set").unwrap_err().code,
            "invalid-arguments"
        );
        assert_eq!(
            parse_command("volume set 1 2").unwrap_err().code,
            "invalid-arguments"
        );
        assert_eq!(
            parse_command("not-a-command").unwrap_err().code,
            "unknown-command"
        );
        assert_eq!(
            parse_command("   ").unwrap_err().code,
            "unknown-command"
        );
    }

    #[test]
    fn json_views_report_percentages_and_omit_media_art_bytes() {
        let volume = volume_json(Some(0.425), true);
        assert_eq!(volume["available"], true);
        assert_eq!(volume["percent"], 42.5);
        assert_eq!(volume["muted"], true);
        assert_eq!(volume_json(None, false)["available"], false);
        assert!(volume_json(None, false)["percent"].is_null());

        let brightness = brightness_json(Some(0.8));
        assert_eq!(brightness["available"], true);
        assert_eq!(brightness["percent"], 80.0);
        assert_eq!(brightness_json(None)["available"], false);

        let media = media_json(Some(&MediaSnapshot {
            title: "Song".into(),
            artist: "Artist".into(),
            playing: true,
            position: Some(12.5),
            length: Some(180.0),
            art_png: Some(vec![1, 2, 3, 4]),
        }));
        assert_eq!(media["available"], true);
        assert_eq!(media["title"], "Song");
        assert_eq!(media["artist"], "Artist");
        assert_eq!(media["playing"], true);
        assert_eq!(media["position"], 12.5);
        assert_eq!(media["length"], 180.0);
        assert_eq!(media["has_art"], true);
        assert!(media.get("art_png").is_none());
        assert_eq!(media_json(None)["available"], false);
    }

    #[test]
    fn resources_view_reports_percentages_used_memory_and_gpu() {
        let resources = ResourcesState {
            available: true,
            cpu: 0.37,
            memory_used: 6 << 30,
            memory_total: 16 << 30,
            swap_used: 1 << 30,
            swap_total: 2 << 30,
            load: [1.25, 0.75, 0.5],
            uptime_secs: 3725,
            cpu_freq_ghz: Some(4.2),
            cpu_temp_c: Some(52.),
            gpu: Some(GpuReading {
                name: "Test GPU".into(),
                utilization: Some(0.07),
                memory_used: Some(3725 << 20),
                memory_total: Some(8188 << 20),
                temperature_c: Some(46.),
                clock_mhz: Some(2100),
            }),
            disks: vec![crate::services::system::DiskReading {
                mount: "/".into(),
                fstype: "ext4".into(),
                used: 40 << 30,
                total: 100 << 30,
            }],
            top_apps: vec![crate::services::system::TopAppReading {
                name: "firefox".into(),
                count: 2,
                cpu: 0.125,
                memory: 900 << 20,
            }],
            ..Default::default()
        };
        let value = resources_json(&resources);
        assert_eq!(value["available"], true);
        assert_eq!(value["cpu_percent"], 37.0);
        assert_eq!(value["memory_percent"], 37.5);
        assert_eq!(value["memory_used"], (6u64 << 30));
        assert_eq!(value["memory_total"], (16u64 << 30));
        assert_eq!(value["load"], serde_json::json!([1.25, 0.75, 0.5]));
        assert_eq!(value["gpu"]["name"], "Test GPU");
        assert_eq!(value["gpu"]["percent"], 7.0);
        assert_eq!(value["gpu"]["memory_used"], (3725u64 << 20));
        assert_eq!(value["gpu"]["temperature_c"], 46.0);
        assert_eq!(value["gpu"]["clock_mhz"], 2100);
        assert_eq!(value["disks"][0]["mount"], "/");
        assert_eq!(value["disks"][0]["used"], (40u64 << 30));
        assert_eq!(value["top_apps"][0]["name"], "firefox");
        assert_eq!(value["top_apps"][0]["count"], 2);
        assert_eq!(value["top_apps"][0]["cpu_percent"], 12.5);
        let empty = resources_json(&ResourcesState::default());
        assert_eq!(empty["available"], false);
        assert!(empty["cpu_percent"].is_null());
        assert!(empty["gpu"].is_null());
    }

    #[test]
    fn power_and_state_views_include_battery_profiles_and_clock() {
        let mut snapshot = SystemSnapshot {
            volume: Some(0.5),
            muted: false,
            brightness: Some(0.6),
            battery: Some(0.75),
            battery_status: BatteryStatus::Discharging,
            battery_health: Some(0.92),
            ac_online: false,
            power_profile: Some(PowerProfile::Balanced),
            power_profiles: PowerProfile::ALL.to_vec(),
            trash_full: true,
            clock: "12:34".into(),
            date: "12月30日 周三".into(),
            today: None,
            facts: SystemFacts {
                model: "Blade".into(),
                hostname: "clarion".into(),
                ..Default::default()
            },
            media: None,
            network: Box::new(NetworkSnapshot {
                network: Some("wifi".into()),
                wireless: true,
                bluetooth: Some("耳机".into()),
            }),
            resources: Default::default(),
        };
        let power = power_json(&snapshot, Some(0.8));
        assert_eq!(power["available"], true);
        assert_eq!(power["battery_percent"], 75.0);
        assert_eq!(power["battery_status"], "discharging");
        assert_eq!(power["battery_health_percent"], 92.0);
        assert_eq!(power["ac_online"], false);
        assert_eq!(power["charge_limit_percent"], 80);
        assert_eq!(power["profile"], "balanced");
        assert_eq!(
            power["profiles"],
            serde_json::json!(["power-saver", "balanced", "performance"])
        );

        let state = state_payload(&snapshot, Some(0.8), Some(0.6));
        assert_eq!(state["volume"]["percent"], 50.0);
        assert_eq!(state["brightness"]["percent"], 60.0);
        assert_eq!(state["power"]["charge_limit_percent"], 80);
        assert_eq!(state["trash"]["full"], true);
        assert_eq!(state["facts"]["model"], "Blade");
        assert_eq!(state["network"]["network"], "wifi");
        assert_eq!(state["clock"]["time"], "12:34");
        snapshot.muted = true;
        assert_eq!(volume_json(snapshot.volume, snapshot.muted)["muted"], true);
    }

    #[test]
    fn errors_use_one_stable_json_shape() {
        assert_eq!(
            api_error("unavailable", "音频服务不可用"),
            serde_json::json!({
                "ok": false,
                "error": {"code": "unavailable", "message": "音频服务不可用"}
            })
        );
        let error = parse_command("volume set 200").unwrap_err();
        assert_eq!(error.json()["ok"], false);
        assert_eq!(error.json()["error"]["code"], "out-of-range");
    }

    #[test]
    fn config_pointers_read_and_build_validated_patches() {
        let prefs = serde_json::to_value(crate::preferences::Preferences::default()).unwrap();
        assert_eq!(
            config_get(&prefs, "/theme").unwrap(),
            serde_json::json!("dark")
        );
        assert_eq!(
            config_get(&prefs, "/spin").unwrap_err().code,
            "path-not-found"
        );
        assert_eq!(
            config_get(&prefs, "theme").unwrap_err().code,
            "invalid-path"
        );
        let patch = config_patch(&prefs, "/theme", serde_json::json!("light")).unwrap();
        assert_eq!(patch, serde_json::json!({"theme": "light"}));
        let patch = config_patch(&prefs, "/pinned_app_ids", serde_json::json!(["a.desktop"]))
            .unwrap();
        assert_eq!(patch, serde_json::json!({"pinned_app_ids": ["a.desktop"]}));
        assert_eq!(
            config_patch(&prefs, "/spin", serde_json::json!(1))
                .unwrap_err()
                .code,
            "path-not-found"
        );
    }

    #[test]
    fn config_values_parse_json_when_possible_and_fall_back_to_strings() {
        assert_eq!(config_value("true"), serde_json::json!(true));
        assert_eq!(config_value("48.5"), serde_json::json!(48.5));
        assert_eq!(config_value("[\"a\"]"), serde_json::json!(["a"]));
        assert_eq!(config_value("light"), serde_json::json!("light"));
        assert_eq!(config_value("#0a84ff"), serde_json::json!("#0a84ff"));
    }
}
