//! MPRIS2 media actor: the active player's metadata and transport controls.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command as ProcessCommand, Stdio};
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures::StreamExt as _;
use zbus::Connection;
use zbus::message::Type;
use zbus::zvariant::OwnedValue;

use super::{MediaControl, MediaSnapshot, MediaState, SystemCommand, SystemUpdate};
use crate::preferences::Environment;
use crate::services::actor::{next_wake_when_active, proxy, Wake};
use crate::services::{runtime, Event};

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const DEBOUNCE: Duration = Duration::from_millis(150);
const PLAYING: Duration = Duration::from_secs(5);
const IDLE: Duration = Duration::from_secs(30);

fn string(map: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(|value| String::try_from(value.try_clone().ok()?).ok())
}

fn artists(map: &HashMap<String, OwnedValue>) -> String {
    map.get("xesam:artist")
        .and_then(|value| Vec::<String>::try_from(value.try_clone().ok()?).ok())
        .unwrap_or_default()
        .join(", ")
}

/// What to call untitled media at `url`: a local file's name without its
/// extension, or a web address's site (never its path or query, which can
/// hold a private link).
fn name_from_url(url: &str) -> Option<String> {
    let name = match url.split_once("://") {
        None | Some(("file", _)) => {
            let path = percent_decode(url.strip_prefix("file://").unwrap_or(url));
            std::path::Path::new(&path)
                .file_stem()?
                .to_string_lossy()
                .into_owned()
        }
        Some(("http" | "https" | "rtsp" | "rtmp" | "mms", rest)) => {
            let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
            let host = if host.starts_with('[') {
                host
            } else {
                host.split(':').next()?
            };
            host.strip_prefix("www.").unwrap_or(host).to_owned()
        }
        Some(_) => return None,
    };
    (!name.trim().is_empty()).then_some(name)
}

fn media_title(map: &HashMap<String, OwnedValue>) -> String {
    string(map, "xesam:title")
        .filter(|title| !title.trim().is_empty())
        .or_else(|| string(map, "xesam:url").and_then(|url| name_from_url(&url)))
        .unwrap_or_default()
}

fn seconds(map: &HashMap<String, OwnedValue>, key: &str) -> Option<f64> {
    map.get(key)
        .and_then(|value| i64::try_from(value).ok())
        .map(|micros| micros as f64 / 1_000_000.)
}

async fn player(connection: &Connection) -> Option<(String, String)> {
    let dbus = zbus::fdo::DBusProxy::new(connection).await.ok()?;
    let names = dbus.list_names().await.ok()?;
    let mut fallback = None;
    for name in names {
        if !name.as_str().starts_with(MPRIS_PREFIX) {
            continue;
        }
        let Ok(proxy) = proxy(connection, name.as_str(), MPRIS_PATH, PLAYER_IFACE).await else {
            continue;
        };
        let status: String = proxy
            .get_property("PlaybackStatus")
            .await
            .unwrap_or_default();
        if status == "Playing" {
            return Some((name.as_str().to_owned(), status));
        }
        if fallback.is_none() {
            fallback = Some((name.as_str().to_owned(), status));
        }
    }
    fallback
}

async fn read_state(
    connection: Option<&Connection>,
    environment: &Environment,
    art_cache: &mut Option<(String, Option<Vec<u8>>)>,
) -> MediaState {
    let Some(connection) = connection else {
        return MediaState::default();
    };
    let Some((name, status)) = player(connection).await else {
        return MediaState {
            media: None,
            available: true,
        };
    };
    if status == "Stopped" {
        return MediaState {
            media: None,
            available: true,
        };
    }
    let Ok(player) = proxy(connection, &name, MPRIS_PATH, PLAYER_IFACE).await else {
        return MediaState {
            media: None,
            available: true,
        };
    };
    let metadata: HashMap<String, OwnedValue> = player
        .get_property("Metadata")
        .await
        .unwrap_or_default();
    let title = media_title(&metadata);
    if title.is_empty() {
        return MediaState {
            media: None,
            available: true,
        };
    }
    let artist = artists(&metadata);
    let length = seconds(&metadata, "mpris:length");
    let position = player
        .get_property::<i64>("Position")
        .await
        .ok()
        .map(|micros| micros as f64 / 1_000_000.);
    let art_url = string(&metadata, "mpris:artUrl").unwrap_or_default();
    let art_png = if art_url.is_empty() {
        None
    } else if let Some((cached_url, cached)) = art_cache.as_ref() {
        if cached_url == &art_url {
            cached.clone()
        } else {
            let decoded = media_art(&art_url, environment);
            *art_cache = Some((art_url.clone(), decoded.clone()));
            decoded
        }
    } else {
        let decoded = media_art(&art_url, environment);
        *art_cache = Some((art_url.clone(), decoded.clone()));
        decoded
    };
    MediaState {
        media: Some(Box::new(MediaSnapshot {
            title,
            artist,
            playing: status == "Playing",
            position,
            length,
            art_png,
        })),
        available: true,
    }
}

async fn transport(connection: &Connection, control: &MediaControl) -> Result<(), String> {
    let (name, _) = player(connection).await.ok_or("no media player")?;
    let player = proxy(connection, &name, MPRIS_PATH, PLAYER_IFACE)
        .await
        .map_err(|error| error.to_string())?;
    let method = match control {
        MediaControl::PlayPause => "PlayPause",
        MediaControl::Next => "Next",
        MediaControl::Previous => "Previous",
    };
    let _: () = player.call(method, &()).await.map_err(|error| error.to_string())?;
    Ok(())
}

async fn signal_stream() -> futures::stream::BoxStream<'static, ()> {
    let Ok(connection) = runtime::session().await else {
        return futures::stream::pending().boxed();
    };
    let rule = zbus::MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("org.freedesktop.DBus.Properties")
        .and_then(|rule| rule.member("PropertiesChanged"))
        .map(|rule| rule.build());
    let Ok(rule) = rule else {
        return futures::stream::pending().boxed();
    };
    match zbus::MessageStream::for_match_rule(rule, &connection, Some(256)).await {
        Ok(signals) => signals.map(|_| ()).boxed(),
        Err(_) => futures::stream::pending().boxed(),
    }
}

pub fn start(events: Sender<Event>, environment: Environment) -> Sender<SystemCommand> {
    let (commands, incoming) = async_channel::bounded(16);
    runtime::spawn("system-mpris", run(events, incoming, environment));
    commands
}

async fn run(events: Sender<Event>, commands: Receiver<SystemCommand>, environment: Environment) {
    let mut signals = signal_stream().await;
    let mut last: Option<MediaState> = None;
    let mut art_cache = None;
    // The bar's now-playing chip needs live MPRIS updates even when the
    // control center is closed.
    let mut active = true;
    loop {
        let connection = runtime::session().await.ok();
        let state = read_state(connection.as_ref(), &environment, &mut art_cache).await;
        if last.as_ref() != Some(&state) {
            let _ = events
                .send(Event::System(SystemUpdate::Media(state.clone())))
                .await;
            last = Some(state.clone());
        }
        let fallback = if state.media.as_ref().is_some_and(|media| media.playing) {
            PLAYING
        } else {
            IDLE
        };
        match next_wake_when_active(
            "mpris",
            &mut signals,
            &commands,
            DEBOUNCE,
            fallback,
            active,
        )
        .await
        {
            Wake::Command(SystemCommand::Shutdown) | Wake::Closed => return,
            Wake::Command(SystemCommand::SetInterest { media, .. }) => active = media,
            Wake::Command(SystemCommand::Media(control)) => {
                if let Ok(connection) = runtime::session().await {
                    if let Err(error) = transport(&connection, &control).await {
                        eprintln!("mpris: {error}");
                    }
                }
            }
            Wake::Command(_) | Wake::Refresh => {}
        }
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Turn an MPRIS `mpris:artUrl` into a small PNG. Local files are read
/// directly; http(s) covers are fetched with curl into a bounded temp file.
fn media_art(url: &str, environment: &Environment) -> Option<Vec<u8>> {
    let bytes = if url.starts_with("http://") || url.starts_with("https://") {
        fetch_remote_art(url, environment)?
    } else {
        let path = if let Some(rest) = url.strip_prefix("file://") {
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            PathBuf::from(percent_decode(rest))
        } else if url.starts_with('/') {
            PathBuf::from(url)
        } else {
            return None;
        };
        if std::fs::metadata(&path).ok()?.len() > 8 * 1024 * 1024 {
            return None;
        }
        std::fs::read(&path).ok()?
    };
    let image = image::load_from_memory(&bytes).ok()?;
    let thumbnail = image.thumbnail(256, 256);
    let mut png = Vec::new();
    thumbnail
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

fn fetch_remote_art(url: &str, environment: &Environment) -> Option<Vec<u8>> {
    let path = std::env::temp_dir().join(format!("clarion-media-art-{}.img", std::process::id()));
    let status = ProcessCommand::new("curl")
        .args(["-sL", "--max-time", "3", "--max-filesize", "8388608", "-o"])
        .arg(&path)
        .arg("--")
        .arg(url)
        .env_clear()
        .envs(environment)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    if !status.success() {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let bytes = std::fs::read(&path).ok();
    let _ = std::fs::remove_file(&path);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_convert_microseconds() {
        let mut map = HashMap::new();
        map.insert("mpris:length".into(), 90_000_000i64.into());
        assert_eq!(seconds(&map, "mpris:length"), Some(90.0));
    }

    #[test]
    fn media_art_urls_decode_to_png_thumbnails() {
        assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
        let directory = tempfile::tempdir().unwrap();
        let cover = directory.path().join("cover with space.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([20, 80, 100, 255]))
            .save(&cover)
            .unwrap();
        let url = format!("file://{}", cover.display().to_string().replace(' ', "%20"));
        let environment = Environment::new();
        let png = media_art(&url, &environment).expect("a local cover decodes");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        assert!(media_art("ftp://example.com/cover.png", &environment).is_none());
        assert!(media_art("file:///missing/cover.png", &environment).is_none());
    }

    #[test]
    fn untitled_media_uses_a_safe_file_or_site_name() {
        let title = |title: Option<&str>, url: Option<&str>| {
            let mut map = HashMap::new();
            if let Some(url) = url {
                map.insert(
                    "xesam:url".into(),
                    zbus::zvariant::Value::from(url).try_to_owned().unwrap(),
                );
            }
            if let Some(title) = title {
                map.insert(
                    "xesam:title".into(),
                    zbus::zvariant::Value::from(title).try_to_owned().unwrap(),
                );
            }
            media_title(&map)
        };
        assert_eq!(
            title(None, Some("file:///home/u/Videos/Montaza%20at%20dusk.mkv")),
            "Montaza at dusk"
        );
        assert_eq!(title(Some(" "), Some("/home/u/Videos/ميناء.webm")), "ميناء");
        assert_eq!(
            title(None, Some("https://www.example.org/watch?v=1&token=secret")),
            "example.org"
        );
        assert_eq!(
            title(None, Some("http://user:pw@example.org:8080/live")),
            "example.org"
        );
        assert_eq!(title(Some("The sea"), Some("file:///tmp/a.mkv")), "The sea");
        for nothing in [
            Some(""),
            Some("file:///"),
            Some("https://"),
            Some("fd://3"),
            Some("/"),
            None,
        ] {
            assert_eq!(title(None, nothing), "", "{nothing:?}");
        }
    }

    #[test]
    fn artists_join_the_mpris_array() {
        let mut map = HashMap::new();
        map.insert(
            "xesam:artist".into(),
            zbus::zvariant::Value::from(vec!["A", "B"]).try_to_owned().unwrap(),
        );
        assert_eq!(artists(&map), "A, B");
    }
}
