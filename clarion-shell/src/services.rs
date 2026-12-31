//! Native desktop services. UI commands never perform D-Bus or clipboard I/O.
mod actor;
mod bus;
mod clipboard;
mod history;
#[cfg(test)]
mod native_tests;
mod polkit;
mod runtime;
pub(crate) mod system;

use std::time::{SystemTime, UNIX_EPOCH};

use async_channel::{Receiver, Sender};

pub use crate::polkit::{AuthIdentity, AuthRequest, AuthStatus};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub id: u32,
    pub app: String,
    /// The icon the application offered in `Notify`: an absolute path or a
    /// freedesktop icon name. `None` means the card falls back to the app's
    /// catalog artwork, then to a generic bell.
    pub icon: Option<String>,
    pub title: String,
    pub body: String,
    pub actions: Vec<(String, String)>,
    pub created_at: u64,
    pub unread: bool,
    /// Pinned notifications stay in the center and are never expired by the
    /// service; the card shows the pin state in its header.
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayItem {
    pub id: String,
    pub owner: String,
    pub path: String,
    pub title: String,
    pub icon_name: String,
    pub icon_png: Option<Vec<u8>>,
    pub status: String,
    pub menu_path: Option<String>,
    pub item_is_menu: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryKind {
    Text,
    Image,
    Screenshot,
    /// A `text/uri-list` capture whose entries are all local files.
    Files,
    /// An opaque payload the shell cannot render, e.g. a PDF or a video the
    /// application offered as raw bytes. Videos are not their own class: they
    /// ride the file tag with the other non-text payloads.
    Binary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: String,
    pub kind: HistoryKind,
    pub text: String,
    pub thumbnail_png: Option<Vec<u8>>,
    pub pinned: bool,
    pub created_at: u64,
    pub file_path: Option<std::path::PathBuf>,
    /// The clipboard offer this entry came from, e.g. `text/plain`.
    pub mime: String,
    /// The payload size in bytes, before any thumbnail re-encoding.
    pub bytes: usize,
    /// Pixel size for image and screenshot entries, read while thumbnailing.
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub visible: bool,
    pub separator: bool,
    pub toggle: Option<bool>,
    /// The owner's device/menu icon: a freedesktop icon name when given.
    pub icon_name: Option<String>,
    /// The same icon as raw bytes (dbusmenu `icon-data`), already normalized
    /// to PNG so the view can cache and paint it directly.
    pub icon_png: Option<Vec<u8>>,
    pub children: Vec<MenuItem>,
}

/// The dialog's live state. The service owns authentication; the UI owns only
/// what the user sees, so a failed password can retry without a new request.
#[derive(Clone, Debug)]
pub struct AuthView {
    pub request: AuthRequest,
    pub prompt: String,
    /// Whether the PAM prompt echoes (a username) or must be masked.
    pub echo: bool,
    pub error: Option<String>,
    pub info: Option<String>,
    pub submitting: bool,
}

#[derive(Clone, Debug)]
pub enum Event {
    Notifications(Vec<Notification>),
    Tray(Vec<TrayItem>),
    History {
        entries: Vec<HistoryEntry>,
        paused: bool,
        available: bool,
    },
    TrayMenu {
        id: String,
        items: Vec<MenuItem>,
    },
    /// A new polkit request is now at the front of the queue.
    AuthRequest(AuthRequest),
    AuthPrompt {
        cookie: String,
        text: String,
        echo: bool,
    },
    AuthInfo {
        cookie: String,
        text: String,
    },
    AuthError {
        cookie: String,
        text: String,
    },
    /// The helper rejected the attempt. The request stays pending so the user
    /// can type another password.
    AuthFailed {
        cookie: String,
        text: String,
    },
    /// The request completed or was cancelled.
    AuthClosed {
        cookie: String,
    },
    /// Registration state changed; surfaced as a quiet diagnostic.
    AuthStatus(AuthStatus),
    /// One domain of the unified system state changed.
    System(crate::services::system::SystemUpdate),
    Error(String),
}

#[derive(Clone, Debug)]
pub enum Command {
    /// Start the clipboard worker without issuing a real clipboard action.
    /// Used when Spotlight's clipboard page is opened.
    EnsureClipboard,
    /// Start the tray/notification D-Bus connection. The Bar sends this after
    /// the wallpaper beat, so the session bus is not touched during background
    /// startup.
    EnsureBus,
    /// Start and register the polkit authentication agent.
    EnsurePolkit,
    Copy(String),
    Pin(String),
    Delete(String),
    #[cfg(test)]
    Clear,
    Pause(bool),
    RecordScreenshot(std::path::PathBuf),
    TrayActivate {
        id: String,
        x: i32,
        y: i32,
    },
    GetMenu(String),
    MenuClick {
        id: String,
        item: i32,
    },
    NotificationAction {
        id: u32,
        action: String,
    },
    DismissNotification(u32),
    MarkRead,
    Dnd(bool),
    /// Send one PAM answer to the authentication helper.
    AuthSubmit {
        cookie: String,
        secret: String,
    },
    /// Abandon one pending polkit request.
    AuthCancel {
        cookie: String,
    },
    /// One unified system command (audio, power, media, backlight, trash,
    /// facts, clock or interest).
    System(crate::services::system::SystemCommand),
    Shutdown,
}

pub struct ServiceHandle {
    commands: Sender<Command>,
}

impl ServiceHandle {
    pub fn send(&self, command: Command) {
        let _ = self.try_send(command);
    }

    /// Enqueues a command, returning false when the service is gone.
    pub fn try_send(&self, command: Command) -> bool {
        self.commands.try_send(command).is_ok()
    }

    /// Test-only: keep every command on a channel instead of starting the
    /// native services, so a test can assert what the UI asked for.
    #[cfg(test)]
    pub fn test_channel(capacity: usize) -> (Self, Receiver<Command>) {
        let (commands, receiver) = async_channel::bounded(capacity);
        (Self { commands }, receiver)
    }
}
impl Drop for ServiceHandle {
    fn drop(&mut self) {
        let _ = self.commands.try_send(Command::Shutdown);
    }
}

/// What the service runtime needs from the Shell at startup.
#[derive(Clone, Debug)]
pub struct ServiceOptions {
    pub preview: bool,
    pub environment: crate::preferences::Environment,
    pub clock_seconds: bool,
}

/// Releases startup code once the Shell has settled, then periodically.
pub(crate) fn start_resident_code_release() {
    runtime::spawn("resident-code", async {
        for wait in clarion_residency::INITIAL_DELAYS
            .into_iter()
            .chain(std::iter::repeat(clarion_residency::REPEAT_DELAY))
        {
            runtime::sleep(wait).await;
            let _ = runtime::unblock(clarion_residency::release_resident_code).await;
        }
    });
}

pub fn start(sender: Sender<Event>, options: ServiceOptions) -> ServiceHandle {
    let preview = options.preview;
    let (commands, receiver) = async_channel::unbounded();
    if preview {
        let _ = sender.try_send(Event::Tray(Vec::new()));
        let _ = sender.try_send(Event::Notifications(Vec::new()));
        let _ = sender.try_send(Event::History {
            entries: Vec::new(),
            paused: false,
            available: false,
        });
        return ServiceHandle { commands };
    }
    let (clipboard_commands, clipboard_rx) = async_channel::unbounded();
    let (bus_commands, bus_rx) = async_channel::unbounded();
    let (polkit_commands, polkit_rx) = async_channel::unbounded();
    let bus_events = sender.clone();
    let bus_error_events = sender.clone();
    let clipboard_events = sender.clone();
    let polkit_events = sender.clone();
    let polkit_error_events = sender.clone();
    let system = crate::services::system::start(sender.clone(), &options);

    runtime::spawn("services-bus", async move {
        if let Err(error) = bus::run(bus_events, bus_rx).await {
            let _ = bus_error_events
                .send(Event::Error(format!("桌面服务：{error:#}")))
                .await;
        }
    });
    runtime::spawn("services-polkit", async move {
        if let Err(error) = polkit::run(polkit_events, polkit_rx).await {
            note_polkit_error(&polkit_error_events, error);
        }
    });
    runtime::spawn(
        "services-router",
        route(
            receiver,
            clipboard_commands,
            clipboard_rx,
            bus_commands,
            polkit_commands,
            system,
            clipboard_events,
        ),
    );
    ServiceHandle { commands }
}

fn note_clipboard_error(events: &Sender<Event>, error: anyhow::Error) {
    let _ = events.try_send(Event::Error(format!("剪贴板服务：{error:#}")));
}

fn note_polkit_error(events: &Sender<Event>, error: anyhow::Error) {
    let _ = events.try_send(Event::AuthStatus(AuthStatus::unavailable(format!(
        "polkit 认证代理：{error:#}"
    ))));
}

async fn route(
    receiver: Receiver<Command>,
    clipboard: Sender<Command>,
    clipboard_rx: Receiver<Command>,
    bus: Sender<Command>,
    polkit: Sender<Command>,
    system: Sender<crate::services::system::SystemCommand>,
    clipboard_events: Sender<Event>,
) {
    let mut clipboard_rx = Some(clipboard_rx);
    let mut clipboard_started = false;
    while let Ok(command) = receiver.recv().await {
        if matches!(command, Command::Shutdown) {
            if clipboard_started {
                let _ = clipboard.send(Command::Shutdown).await;
            }
            let _ = bus.send(Command::Shutdown).await;
            let _ = polkit.send(Command::Shutdown).await;
            let _ = system
                .send(crate::services::system::SystemCommand::Shutdown)
                .await;
            return;
        }
        if let Command::System(command) = command {
            let _ = system.send(command).await;
            continue;
        }
        let clipboard_command = matches!(
            command,
            Command::Copy(_)
                | Command::Pin(_)
                | Command::Delete(_)
                | Command::Pause(_)
                | Command::RecordScreenshot(_)
                | Command::EnsureClipboard
        ) || {
            #[cfg(test)]
            {
                matches!(&command, Command::Clear)
            }
            #[cfg(not(test))]
            {
                false
            }
        };
        let polkit_command = matches!(
            command,
            Command::EnsurePolkit | Command::AuthSubmit { .. } | Command::AuthCancel { .. }
        );
        if clipboard_command && !clipboard_started {
            let Some(receiver) = clipboard_rx.take() else {
                continue;
            };
            let events = clipboard_events.clone();
            let _ = std::thread::Builder::new()
                .name("clarion-clipboard".into())
                .spawn(move || {
                    if let Err(error) = clipboard::run(events.clone(), receiver) {
                        note_clipboard_error(&events, error);
                    }
                });
            clipboard_started = true;
        }
        let ensure_clipboard = matches!(command, Command::EnsureClipboard);
        if ensure_clipboard {
            // Starting the worker is the whole request; it emits its initial
            // History snapshot on its own.
            continue;
        }
        let destination = if clipboard_command {
            &clipboard
        } else if polkit_command {
            &polkit
        } else {
            &bus
        };
        let _ = destination.send(command).await;
    }
    if clipboard_started {
        let _ = clipboard.send(Command::Shutdown).await;
    }
    let _ = bus.send(Command::Shutdown).await;
    let _ = polkit.send(Command::Shutdown).await;
    let _ = system
        .send(crate::services::system::SystemCommand::Shutdown)
        .await;
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
