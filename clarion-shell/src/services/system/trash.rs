//! Trash actor: watches the freedesktop Trash directory and empties it.

use std::path::PathBuf;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures::FutureExt as _;
use inotify::{Inotify, WatchMask};

use super::{SystemCommand, SystemUpdate, TrashCommand};
use crate::preferences::Environment;
use crate::services::{runtime, Event};

const FALLBACK: Duration = Duration::from_secs(10);

fn trash_dir(environment: &Environment) -> Option<PathBuf> {
    environment
        .get("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            environment
                .get("HOME")
                .map(|home| PathBuf::from(home).join(".local/share"))
        })
        .map(|data| data.join("Trash/files"))
}

fn full(path: &PathBuf) -> bool {
    std::fs::read_dir(path)
        .ok()
        .is_some_and(|mut entries| entries.next().is_some())
}

fn watch(path: PathBuf, poke: Sender<()>) {
    let Ok(mut inotify) = Inotify::init() else {
        return;
    };
    let mask = WatchMask::CREATE
        | WatchMask::DELETE
        | WatchMask::MOVED_TO
        | WatchMask::MOVED_FROM
        | WatchMask::DELETE_SELF;
    if inotify.watches().add(&path, mask).is_err() {
        return;
    }
    let mut buffer = [0u8; 4096];
    loop {
        match inotify.read_events_blocking(&mut buffer) {
            Ok(events) => {
                if events.into_iter().next().is_some() && poke.send_blocking(()).is_err() {
                    return;
                }
            }
            Err(_) => return,
        }
    }
}

pub fn start(events: Sender<Event>, environment: Environment) -> Sender<SystemCommand> {
    let (commands, incoming) = async_channel::bounded(8);
    let (poke, pokes) = async_channel::bounded(4);
    if let Some(path) = trash_dir(&environment) {
        if path.is_dir() {
            let path = path.clone();
            let poke = poke.clone();
            let _ = std::thread::Builder::new()
                .name("clarion-trash".into())
                .spawn(move || watch(path, poke));
        }
    }
    runtime::spawn("system-trash", run(events, incoming, pokes, poke, environment));
    commands
}

async fn run(
    events: Sender<Event>,
    commands: Receiver<SystemCommand>,
    pokes: Receiver<()>,
    keep: Sender<()>,
    environment: Environment,
) {
    let _keep = keep;
    let mut last: Option<bool> = None;
    loop {
        crate::diagnostics::service_wake("trash");
        let state = trash_dir(&environment).is_some_and(|path| full(&path));
        if last != Some(state) {
            let _ = events.send(Event::System(SystemUpdate::Trash(state))).await;
            last = Some(state);
        }
        let command = commands.recv();
        let poke = pokes.recv();
        let timer = runtime::sleep(FALLBACK);
        futures::pin_mut!(command, poke, timer);
        futures::select_biased! {
            command = command.fuse() => match command {
                Ok(SystemCommand::Shutdown) | Err(_) => return,
                Ok(SystemCommand::Trash(TrashCommand::Empty)) => {
                    let environment = environment.clone();
                    if let Err(error) = runtime::unblock(move || {
                        std::process::Command::new("gio")
                            .args(["trash", "--empty"])
                            .envs(&environment)
                            .status()
                    })
                    .await
                    {
                        eprintln!("trash: {error}");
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
    fn a_trash_directory_is_full_only_when_it_has_entries() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("files");
        std::fs::create_dir_all(&path).unwrap();
        assert!(!full(&path));
        std::fs::write(path.join("item"), b"x").unwrap();
        assert!(full(&path));
    }
}
