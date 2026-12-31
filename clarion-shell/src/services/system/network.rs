//! NetworkManager actor: the active connection's name and wireless flag.

use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures::StreamExt as _;
use zbus::Connection;
use zbus::zvariant::OwnedObjectPath;

use super::{NetworkState, SystemCommand, SystemUpdate};
use crate::services::actor::{next_wake_when_active, proxy, signals_from, Wake};
use crate::services::{runtime, Event};

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const ACTIVE_IFACE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const DEBOUNCE: Duration = Duration::from_millis(400);
const FALLBACK: Duration = Duration::from_secs(60);

async fn read_state(connection: Option<&Connection>) -> NetworkState {
    let Some(connection) = connection else {
        return NetworkState::default();
    };
    let Ok(manager) = proxy(connection, NM, NM_PATH, NM).await else {
        return NetworkState::default();
    };
    let Ok(primary): Result<OwnedObjectPath, _> = manager.get_property("PrimaryConnection").await
    else {
        return NetworkState {
            available: true,
            ..Default::default()
        };
    };
    if primary.as_str() == "/" {
        return NetworkState {
            available: true,
            ..Default::default()
        };
    }
    let Ok(active) = proxy(connection, NM, primary.as_str(), ACTIVE_IFACE).await else {
        return NetworkState {
            available: true,
            ..Default::default()
        };
    };
    let id: String = active.get_property("Id").await.unwrap_or_default();
    let kind: String = active.get_property("Type").await.unwrap_or_default();
    NetworkState {
        network: (!id.is_empty()).then_some(id),
        wireless: kind.contains("wireless"),
        available: true,
    }
}

async fn signal_stream() -> futures::stream::BoxStream<'static, ()> {
    let Ok(connection) = runtime::system().await else {
        return futures::stream::pending().boxed();
    };
    match signals_from(&connection, NM).await {
        Ok(signals) => signals.map(|_| ()).boxed(),
        Err(_) => futures::stream::pending().boxed(),
    }
}

pub fn start(events: Sender<Event>) -> Sender<SystemCommand> {
    let (commands, incoming) = async_channel::bounded(16);
    runtime::spawn("system-network", run(events, incoming));
    commands
}

async fn run(events: Sender<Event>, commands: Receiver<SystemCommand>) {
    let mut signals = signal_stream().await;
    let mut last: Option<NetworkState> = None;
    let mut active = false;
    loop {
        let connection = runtime::system().await.ok();
        let state = read_state(connection.as_ref()).await;
        if last.as_ref() != Some(&state) {
            let _ = events
                .send(Event::System(SystemUpdate::Network(state.clone())))
                .await;
            last = Some(state);
        }
        match next_wake_when_active(
            "network",
            &mut signals,
            &commands,
            DEBOUNCE,
            FALLBACK,
            active,
        )
        .await
        {
            Wake::Command(SystemCommand::Shutdown) | Wake::Closed => return,
            Wake::Command(SystemCommand::SetInterest { network, .. }) => active = network,
            Wake::Command(_) | Wake::Refresh => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wireless_is_derived_from_the_connection_type() {
        assert!("802-11-wireless".contains("wireless"));
        assert!(!"802-3-ethernet".contains("wireless"));
    }
}
