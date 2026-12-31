//! BlueZ actor: the connected device, or whether the adapter is powered.

use std::collections::HashMap;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures::StreamExt as _;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use super::{BluetoothState, SystemCommand, SystemUpdate};
use crate::services::actor::{next_wake_when_active, proxy, signals_from, Wake};
use crate::services::{runtime, Event};

const BLUEZ: &str = "org.bluez";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const DEBOUNCE: Duration = Duration::from_millis(400);
const FALLBACK: Duration = Duration::from_secs(60);

type Managed = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

fn string(map: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(|value| String::try_from(value.try_clone().ok()?).ok())
}

fn powered(map: &HashMap<String, OwnedValue>) -> bool {
    map.get("Powered")
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false)
}

fn connected(map: &HashMap<String, OwnedValue>) -> bool {
    map.get("Connected")
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false)
}

fn state(objects: &Managed) -> BluetoothState {
    let mut adapter_powered = false;
    let mut connected_name: Option<String> = None;
    for interfaces in objects.values() {
        if let Some(adapter) = interfaces.get(ADAPTER) {
            adapter_powered |= powered(adapter);
        }
        if connected_name.is_none() {
            if let Some(device) = interfaces.get(DEVICE).filter(|device| connected(device)) {
                connected_name = string(device, "Name")
                    .or_else(|| string(device, "Alias"))
                    .filter(|name| !name.is_empty());
            }
        }
    }
    if let Some(name) = connected_name {
        return BluetoothState {
            bluetooth: Some(name),
            available: true,
        };
    }
    BluetoothState {
        bluetooth: adapter_powered.then(|| "已开启".to_owned()),
        available: true,
    }
}

async fn read_state(connection: Option<&Connection>) -> BluetoothState {
    let Some(connection) = connection else {
        return BluetoothState::default();
    };
    let Ok(manager) = proxy(connection, BLUEZ, "/", OBJECT_MANAGER).await else {
        return BluetoothState::default();
    };
    let Ok(objects): Result<Managed, _> = manager.call("GetManagedObjects", &()).await else {
        return BluetoothState::default();
    };
    state(&objects)
}

async fn signal_stream() -> futures::stream::BoxStream<'static, ()> {
    let Ok(connection) = runtime::system().await else {
        return futures::stream::pending().boxed();
    };
    match signals_from(&connection, BLUEZ).await {
        Ok(signals) => signals.map(|_| ()).boxed(),
        Err(_) => futures::stream::pending().boxed(),
    }
}

pub fn start(events: Sender<Event>) -> Sender<SystemCommand> {
    let (commands, incoming) = async_channel::bounded(16);
    runtime::spawn("system-bluetooth", run(events, incoming));
    commands
}

async fn run(events: Sender<Event>, commands: Receiver<SystemCommand>) {
    let mut signals = signal_stream().await;
    let mut last: Option<BluetoothState> = None;
    let mut active = false;
    loop {
        let connection = runtime::system().await.ok();
        let state = read_state(connection.as_ref()).await;
        if last.as_ref() != Some(&state) {
            let _ = events
                .send(Event::System(SystemUpdate::Bluetooth(state.clone())))
                .await;
            last = Some(state);
        }
        match next_wake_when_active(
            "bluetooth",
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
    use super::*;

    fn map(pairs: &[(&str, OwnedValue)]) -> HashMap<String, OwnedValue> {
        pairs.iter().map(|(key, value)| ((*key).into(), value.clone())).collect()
    }

    fn value(value: impl Into<zbus::zvariant::Value<'static>>) -> OwnedValue {
        value.into().try_to_owned().unwrap()
    }

    #[test]
    fn a_connected_device_wins_over_a_powered_adapter() {
        let mut objects = Managed::default();
        objects.insert(
            "/org/bluez/hci0".try_into().unwrap(),
            [(
                ADAPTER.into(),
                map(&[("Powered", value(true))]),
            )]
            .into(),
        );
        objects.insert(
            "/org/bluez/hci0/dev".try_into().unwrap(),
            [(
                DEVICE.into(),
                map(&[("Connected", value(true)), ("Name", value("耳机"))]),
            )]
            .into(),
        );
        assert_eq!(state(&objects).bluetooth.as_deref(), Some("耳机"));
    }

    #[test]
    fn a_powered_adapter_without_a_device_reads_enabled() {
        let mut objects = Managed::default();
        objects.insert(
            "/org/bluez/hci0".try_into().unwrap(),
            [(ADAPTER.into(), map(&[("Powered", value(true))]))].into(),
        );
        assert_eq!(state(&objects).bluetooth.as_deref(), Some("已开启"));
    }
}
