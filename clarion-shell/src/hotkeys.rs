// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg_attr(test, allow(dead_code))]
//! Registers the Shell's Spotlight shortcut through `xx-hotkey-v1`.
//!
//! The Shell is an ordinary Wayland client, so it asks the compositor for the
//! shortcut with the client-managed hotkey protocol instead of relying on a
//! compositor-side bind. The compositor stays the arbiter: it can deny a
//! trigger that its own config or the GlobalShortcuts portal already uses.
#[cfg(not(test))]
use std::time::Duration;

use anyhow::{Context, Result};
use async_channel::Sender;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle};

mod xx_hotkey {
    pub mod v1 {
        pub use self::generated::client;

        mod generated {
            pub mod client {
                #![allow(dead_code, non_camel_case_types, unused_unsafe, unused_variables)]
                #![allow(non_upper_case_globals, non_snake_case, unused_imports)]
                #![allow(missing_docs, clippy::all)]

                use wayland_client;
                use wayland_client::protocol::*;

                pub mod __interfaces {
                    use wayland_client::protocol::__interfaces::*;
                    wayland_scanner::generate_interfaces!("../resources/xx-hotkey-v1.xml");
                }
                use self::__interfaces::*;

                wayland_scanner::generate_client_code!("../resources/xx-hotkey-v1.xml");
            }
        }
    }
}

use xx_hotkey::v1::client::xx_hotkey_manager_v1::{self, XxHotkeyManagerV1};
use xx_hotkey::v1::client::xx_hotkey_v1::{self, XxHotkeyV1};

/// Audit name shown by compositor UI and policy.
const APP_ID: &str = "io.github.clarion.Shell";
/// `XKB_KEY_space`; the unshifted keysym the compositor matches.
const SPOTLIGHT_KEYSYM: u32 = 0x20;

struct State {
    manager: Option<XxHotkeyManagerV1>,
    triggered: Sender<()>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &GlobalListContents,
        _connection: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == "xx_hotkey_manager_v1" {
                state.manager = Some(registry.bind::<XxHotkeyManagerV1, _, _>(
                    name,
                    version.min(1),
                    qh,
                    (),
                ));
            }
        }
    }
}

impl Dispatch<XxHotkeyManagerV1, ()> for State {
    fn event(
        _state: &mut Self,
        _manager: &XxHotkeyManagerV1,
        _event: <XxHotkeyManagerV1 as wayland_client::Proxy>::Event,
        _data: &(),
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XxHotkeyV1, ()> for State {
    fn event(
        state: &mut Self,
        _hotkey: &XxHotkeyV1,
        event: xx_hotkey_v1::Event,
        _data: &(),
        _connection: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xx_hotkey_v1::Event::Bound => {}
            xx_hotkey_v1::Event::Denied { reason, message } => {
                eprintln!("clarion shell: Spotlight hotkey denied ({reason:?}): {message}");
            }
            xx_hotkey_v1::Event::Revoked { message } => {
                eprintln!("clarion shell: Spotlight hotkey revoked: {message}");
            }
            xx_hotkey_v1::Event::Triggered { .. } => {
                let _ = state.triggered.try_send(());
            }
            xx_hotkey_v1::Event::Released { .. } => {}
        }
    }
}

/// Start the hotkey thread. Returns `false` when the thread cannot be created.
pub(crate) fn start(triggered: Sender<()>) -> bool {
    #[cfg(test)]
    {
        let _ = triggered;
        false
    }
    #[cfg(not(test))]
    {
        std::thread::Builder::new()
            .name("clarion-hotkeys".into())
            .spawn(move || {
                loop {
                    if let Err(error) = run(triggered.clone()) {
                        eprintln!("clarion shell: xx-hotkey unavailable: {error:#}");
                    }
                    // The compositor can restart and lose the protocol; retry.
                    std::thread::sleep(Duration::from_secs(2));
                }
            })
            .is_ok()
    }
}

fn run(triggered: Sender<()>) -> Result<()> {
    let connection = Connection::connect_to_env().context("连接 Wayland 失败")?;
    let (_globals, mut queue) =
        registry_queue_init::<State>(&connection).context("读取 Wayland globals 失败")?;
    let qh = queue.handle();
    let mut state = State {
        manager: None,
        triggered,
    };
    queue.roundtrip(&mut state)?;

    let manager = state
        .manager
        .clone()
        .context("合成器未提供 xx_hotkey_manager_v1")?;
    manager.set_app_id(APP_ID.into());
    let hotkey = manager.create_hotkey(&qh, ());
    hotkey.set_description("Open Spotlight".into());
    hotkey.set_key_trigger(SPOTLIGHT_KEYSYM, xx_hotkey_manager_v1::Modifiers::Super);
    hotkey.commit();
    queue.roundtrip(&mut state)?;

    loop {
        queue.blocking_dispatch(&mut state)?;
    }
}
