//! Audio actor: default sink volume and mute over the PulseAudio native
//! protocol (`pulseaudio` 0.3; compatible with PipeWire's pipewire-pulse).
//!
//! The actor loop runs on the shared runtime. Blocking protocol calls run on
//! `clarion-audio-pulse`; a second connection subscribes to server events on
//! `clarion-audio-events` and pokes the actor. Commands and updates use the
//! common `SystemCommand`/`SystemUpdate` channels.

use std::ffi::CString;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures::FutureExt as _;
use pulseaudio::protocol::{self, ChannelVolume, Command, Volume};

use super::{AudioState, SystemCommand, SystemUpdate};
use crate::preferences::Environment;
use crate::services::{runtime, Event};

/// Last protocol version before servers list per-output encodings.
const PROTOCOL: u16 = 20;
const COOKIE_LEN: usize = 256;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const EVENT_READ_TIMEOUT: Duration = Duration::from_secs(30);
const FALLBACK: Duration = Duration::from_secs(10);
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const RECONNECT_MAX: Duration = Duration::from_secs(60);
const NORM: f32 = 0x1_0000 as f32;

#[derive(Clone, Debug, Default)]
struct PulseLocation {
    socket: Option<PathBuf>,
    cookie: Vec<u8>,
}

fn pulse_socket(environment: &Environment) -> Option<PathBuf> {
    let paths = environment
        .get("PULSE_SERVER")
        .filter(|server| server.starts_with("unix:"))
        .map(|server| PathBuf::from(&server[5..]))
        .into_iter()
        .chain(
            environment
                .get("PULSE_RUNTIME_PATH")
                .map(|path| PathBuf::from(path).join("pulse/native")),
        )
        .chain(
            environment
                .get("XDG_RUNTIME_DIR")
                .map(|path| PathBuf::from(path).join("pulse/native")),
        );
    paths.into_iter().find(|path| path.exists())
}

fn pulse_cookie(environment: &Environment) -> Vec<u8> {
    let home = environment.get("HOME").map(PathBuf::from);
    let paths = environment
        .get("PULSE_COOKIE")
        .map(PathBuf::from)
        .into_iter()
        .chain(home.as_ref().map(|home| home.join(".config/pulse/cookie")))
        .chain(home.as_ref().map(|home| home.join(".pulse-cookie")));
    paths
        .filter_map(|path| std::fs::read(path).ok())
        .find(|cookie| cookie.len() == COOKIE_LEN)
        .unwrap_or_else(|| vec![0; COOKIE_LEN])
}

fn location(environment: &Environment) -> PulseLocation {
    PulseLocation {
        socket: pulse_socket(environment),
        cookie: pulse_cookie(environment),
    }
}

fn linear(volume: &ChannelVolume) -> f32 {
    let channels = volume.channels();
    if channels.is_empty() {
        return 0.;
    }
    channels
        .iter()
        .map(|value| value.as_u32() as f32 / NORM)
        .sum::<f32>()
        / channels.len() as f32
}

fn uniform(channels: usize, value: f32) -> ChannelVolume {
    let mut volume = ChannelVolume::empty();
    let raw = Volume::from_u32_clamped((value.clamp(0., 1.) * NORM).round() as u32);
    for _ in 0..channels.max(1) {
        volume.push(raw);
    }
    volume
}

struct Pulse {
    sock: BufReader<UnixStream>,
    version: u16,
    sequence: u32,
}

impl Pulse {
    fn connect(location: &PulseLocation, name: &str) -> Result<Self, String> {
        let path = location.socket.as_ref().ok_or("no sound server socket")?;
        let stream = UnixStream::connect(path).map_err(|error| error.to_string())?;
        stream
            .set_read_timeout(Some(READ_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let mut sock = BufReader::new(stream);
        let auth = protocol::AuthParams {
            version: PROTOCOL,
            supports_shm: false,
            supports_memfd: false,
            cookie: location.cookie.clone(),
        };
        protocol::write_command_message(sock.get_mut(), 0, &Command::Auth(auth), PROTOCOL)
            .map_err(|error| error.to_string())?;
        let (_, reply) = protocol::read_reply_message::<protocol::AuthReply>(&mut sock, PROTOCOL)
            .map_err(|error| error.to_string())?;
        let version = PROTOCOL.min(reply.version);
        let mut properties = protocol::Props::new();
        properties.set(
            protocol::Prop::ApplicationName,
            CString::new(name).map_err(|error| error.to_string())?,
        );
        protocol::write_command_message(
            sock.get_mut(),
            1,
            &Command::SetClientName(properties),
            version,
        )
        .map_err(|error| error.to_string())?;
        protocol::read_reply_message::<protocol::SetClientNameReply>(&mut sock, version)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            sock,
            version,
            sequence: 2,
        })
    }

    fn request<T: protocol::CommandReply>(&mut self, command: Command) -> Result<T, String> {
        self.sequence += 1;
        protocol::write_command_message(
            self.sock.get_mut(),
            self.sequence,
            &command,
            self.version,
        )
        .map_err(|error| error.to_string())?;
        protocol::read_reply_message::<T>(&mut self.sock, self.version)
            .map(|(_, reply)| reply)
            .map_err(|error| error.to_string())
    }

    fn ack(&mut self, command: Command) -> Result<(), String> {
        self.sequence += 1;
        protocol::write_command_message(
            self.sock.get_mut(),
            self.sequence,
            &command,
            self.version,
        )
        .map_err(|error| error.to_string())?;
        protocol::read_ack_message(&mut self.sock)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn defaults(&mut self) -> Result<(Option<CString>, Option<CString>), String> {
        let info: protocol::ServerInfo = self.request(Command::GetServerInfo)?;
        Ok((info.default_sink_name, info.default_source_name))
    }

    fn sink(&mut self, name: CString) -> Result<protocol::SinkInfo, String> {
        self.request(Command::GetSinkInfo(protocol::GetSinkInfo {
            index: None,
            name: Some(name),
        }))
    }
}

type Job = Box<dyn FnOnce(&mut Option<Pulse>) + Send>;

struct PulseWorker {
    jobs: async_channel::Sender<Job>,
}

impl PulseWorker {
    fn start(location: PulseLocation) -> Self {
        let (jobs, receiver) = async_channel::unbounded::<Job>();
        let _ = std::thread::Builder::new()
            .name("clarion-audio-pulse".into())
            .spawn(move || {
                let mut connection: Option<Pulse> = None;
                while let Ok(job) = receiver.recv_blocking() {
                    if connection.is_none() {
                        connection = Pulse::connect(&location, "Clarion Shell").ok();
                    }
                    job(&mut connection);
                }
            });
        Self { jobs }
    }

    async fn run<T, F>(&self, job: F) -> Option<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Option<Pulse>) -> T + Send + 'static,
    {
        let (tx, rx) = futures::channel::oneshot::channel();
        self.jobs
            .send(Box::new(move |connection| {
                let _ = tx.send(job(connection));
            }))
            .await
            .ok()?;
        rx.await.ok()
    }
}

fn read_state(connection: &mut Option<Pulse>) -> AudioState {
    let Some(pulse) = connection.as_mut() else {
        return AudioState::default();
    };
    let Ok((Some(sink), _)) = pulse.defaults() else {
        return AudioState::default();
    };
    let Ok(sink) = pulse.sink(sink) else {
        return AudioState::default();
    };
    AudioState {
        volume: Some(linear(&sink.cvolume) as f64),
        muted: sink.muted,
        available: true,
    }
}

fn valid_volume(value: f64) -> bool {
    value.is_finite() && (0. ..=1.).contains(&value)
}

fn apply(connection: &mut Option<Pulse>, command: &SystemCommand) -> Result<(), String> {
    let SystemCommand::Audio(command) = command else {
        return Ok(());
    };
    let Some(pulse) = connection.as_mut() else {
        return Err("no sound server".into());
    };
    let (sink, _) = pulse.defaults()?;
    let name = sink.ok_or("no default output")?;
    match command {
        super::AudioCommand::SetVolume(value) => {
            if !valid_volume(*value) {
                return Err("Invalid volume".into());
            }
            let channels = pulse.sink(name.clone())?.cvolume.channels().len();
            pulse.ack(Command::SetSinkVolume(protocol::SetDeviceVolumeParams {
                device_index: None,
                device_name: Some(name),
                volume: uniform(channels, *value as f32),
            }))?;
        }
        super::AudioCommand::SetMuted(muted) => {
            pulse.ack(Command::SetSinkMute(protocol::SetDeviceMuteParams {
                device_index: None,
                device_name: Some(name),
                mute: *muted,
            }))?;
        }
    }
    Ok(())
}

struct PulseEventGuard(Arc<AtomicBool>);

impl Drop for PulseEventGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

fn watch_events(
    location: PulseLocation,
    poke: async_channel::Sender<()>,
    alive: Arc<AtomicBool>,
) {
    let _guard = PulseEventGuard(alive.clone());
    let mut backoff = runtime::Backoff::new(RECONNECT_DELAY, RECONNECT_MAX);
    while alive.load(Ordering::Relaxed) {
        let result = (|| -> Result<(), String> {
            let mut pulse = Pulse::connect(&location, "Clarion Shell (events)")?;
            pulse
                .sock
                .get_ref()
                .set_read_timeout(Some(EVENT_READ_TIMEOUT))
                .map_err(|error| error.to_string())?;
            pulse.ack(Command::Subscribe(
                protocol::SubscriptionMask::SINK
                    | protocol::SubscriptionMask::SOURCE
                    | protocol::SubscriptionMask::SERVER,
            ))?;
            backoff.reset();
            let _ = poke.try_send(());
            loop {
                if !alive.load(Ordering::Relaxed) {
                    return Ok(());
                }
                match protocol::read_command_message(&mut pulse.sock, pulse.version) {
                    Ok((_, Command::SubscribeEvent(_))) => {
                        let _ = poke.try_send(());
                    }
                    Ok(_) => {}
                    Err(protocol::ProtocolError::Io(error))
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        // A silent server: check the guard and keep the same
                        // subscription instead of reconnecting.
                    }
                    Err(error) => return Err(error.to_string()),
                }
            }
        })();
        if !alive.load(Ordering::Relaxed) {
            return;
        }
        if let Err(error) = result {
            eprintln!("audio events: {error}");
        }
        std::thread::sleep(backoff.next_delay());
    }
}

pub fn start(events: Sender<Event>, environment: Environment) -> Sender<SystemCommand> {
    let (commands, incoming) = async_channel::bounded(16);
    let location = location(&environment);
    let worker = PulseWorker::start(location.clone());
    let (poke, pokes) = async_channel::bounded::<()>(1);
    let alive = Arc::new(AtomicBool::new(true));
    if location.socket.is_some() {
        let location = location.clone();
        let poke = poke.clone();
        let alive = alive.clone();
        let _ = std::thread::Builder::new()
            .name("clarion-audio-events".into())
            .spawn(move || watch_events(location, poke, alive));
    }
    // Keep the poke sender alive even without an event thread, so the actor
    // select never busy-loops on a closed channel.
    runtime::spawn(
        "system-audio",
        run(events, incoming, pokes, poke, worker, alive),
    );
    commands
}

async fn run(
    events: Sender<Event>,
    commands: Receiver<SystemCommand>,
    pokes: Receiver<()>,
    keep_poke: Sender<()>,
    worker: PulseWorker,
    alive: Arc<AtomicBool>,
) {
    let _keep_poke = keep_poke;
    let mut last: Option<AudioState> = None;
    loop {
        crate::diagnostics::service_wake("audio");
        let state = worker.run(read_state).await.unwrap_or_default();
        if last.as_ref() != Some(&state) {
            let _ = events
                .send(Event::System(SystemUpdate::Audio(state.clone())))
                .await;
            last = Some(state);
        }

        let command = commands.recv();
        let poke = pokes.recv();
        let timer = runtime::sleep(FALLBACK);
        futures::pin_mut!(command, poke, timer);
        futures::select_biased! {
            command = command.fuse() => match command {
                Ok(SystemCommand::Shutdown) | Err(_) => {
                    alive.store(false, Ordering::Relaxed);
                    return;
                }
                Ok(command @ SystemCommand::Audio(_)) => {
                    let command = command.clone();
                    let result = worker.run(move |connection| apply(connection, &command)).await;
                    if let Some(Err(error)) = result {
                        eprintln!("audio: {error}");
                    }
                }
                Ok(_) => {}
            },
            _ = poke.fuse() => {}
            _ = timer.fuse() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_uses_the_environment_then_a_zero_fill() {
        let directory = tempfile::tempdir().unwrap();
        let cookie = directory.path().join("cookie");
        std::fs::write(&cookie, vec![7u8; COOKIE_LEN]).unwrap();
        let environment: Environment = [
            ("HOME".into(), directory.path().to_string_lossy().into_owned()),
            ("PULSE_COOKIE".into(), cookie.to_string_lossy().into_owned()),
        ]
        .into();
        assert_eq!(pulse_cookie(&environment), vec![7u8; COOKIE_LEN]);
        let empty: Environment = [("HOME".into(), directory.path().join("nohome").to_string_lossy().into_owned())].into();
        assert_eq!(pulse_cookie(&empty), vec![0u8; COOKIE_LEN]);
    }

    #[test]
    fn socket_prefers_the_environment() {
        let directory = tempfile::tempdir().unwrap();
        let native = directory.path().join("pulse/native");
        std::fs::create_dir_all(native.parent().unwrap()).unwrap();
        std::fs::write(&native, b"fixture").unwrap();
        let environment: Environment = [(
            "XDG_RUNTIME_DIR".into(),
            directory.path().to_string_lossy().into_owned(),
        )]
        .into();
        assert_eq!(pulse_socket(&environment), Some(native));
    }

    #[test]
    fn nonfinite_volume_is_rejected() {
        assert!(!valid_volume(f64::NAN));
        assert!(!valid_volume(1.5));
        assert!(valid_volume(0.5));
    }

    #[test]
    fn volume_conversion_roundtrips_and_clamps() {
        let volume = uniform(2, 0.5);
        assert_eq!(volume.channels().len(), 2);
        assert!((linear(&volume) - 0.5).abs() < 1e-4);
        assert!((linear(&uniform(1, 9.0)) - 1.0).abs() < 1e-4);
        assert_eq!(linear(&ChannelVolume::empty()), 0.0);
    }
}
