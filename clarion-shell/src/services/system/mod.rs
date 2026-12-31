//! The unified system service: state, domain actors and the command router.

mod audio;
mod backlight;
mod bluetooth;
mod clock;
mod facts;
mod mpris;
mod network;
mod power;
mod resources;
mod trash;
pub mod state;

pub use clock::ClockCommand;
pub use state::*;

use async_channel::{Receiver, Sender};

use crate::services::{runtime, Event, ServiceOptions};

/// Starts the system service and returns its command sender.
pub(crate) fn start(events: Sender<Event>, options: &ServiceOptions) -> Sender<SystemCommand> {
    let (commands, incoming) = async_channel::bounded(64);
    let clock = clock::start(events.clone(), options.clock_seconds);
    let backlight = backlight::start(events.clone(), options.environment.clone());
    let audio = audio::start(events.clone(), options.environment.clone());
    let power = power::start(events.clone());
    let network = network::start(events.clone());
    let bluetooth = bluetooth::start(events.clone());
    let mpris = mpris::start(events.clone(), options.environment.clone());
    let trash = trash::start(events.clone(), options.environment.clone());
    let facts = facts::start(events.clone(), options.environment.clone());
    let resources = resources::start(events.clone());
    runtime::spawn(
        "system-router",
        route(
            incoming, clock, backlight, audio, power, network, bluetooth, mpris, trash,
            facts, resources,
        ),
    );
    commands
}

#[allow(clippy::too_many_arguments)]
async fn route(
    commands: Receiver<SystemCommand>,
    clock: Sender<ClockCommand>,
    backlight: Sender<SystemCommand>,
    audio: Sender<SystemCommand>,
    power: Sender<SystemCommand>,
    network: Sender<SystemCommand>,
    bluetooth: Sender<SystemCommand>,
    mpris: Sender<SystemCommand>,
    trash: Sender<SystemCommand>,
    facts: Sender<SystemCommand>,
    resources: Sender<SystemCommand>,
) {
    while let Ok(command) = commands.recv().await {
        let closing = matches!(command, SystemCommand::Shutdown);
        let sent = match command {
            SystemCommand::SetClockSeconds(value) => {
                clock.send(ClockCommand::SetSeconds(value)).await.is_ok()
            }
            SystemCommand::Shutdown => {
                let _ = clock.send(ClockCommand::Shutdown).await;
                for sender in [
                    &backlight, &audio, &power, &network, &bluetooth, &mpris, &trash, &facts,
                    &resources,
                ] {
                    let _ = sender.send(SystemCommand::Shutdown).await;
                }
                true
            }
            command @ SystemCommand::Backlight(_) => backlight.send(command).await.is_ok(),
            command @ SystemCommand::Audio(_) => audio.send(command).await.is_ok(),
            command @ SystemCommand::Power(_) => power.send(command).await.is_ok(),
            command @ SystemCommand::Media(_) => mpris.send(command).await.is_ok(),
            command @ SystemCommand::Trash(_) => trash.send(command).await.is_ok(),
            SystemCommand::Facts => facts.send(SystemCommand::Facts).await.is_ok(),
            SystemCommand::SetInterest { media, network: wifi } => {
                let _ = network
                    .send(SystemCommand::SetInterest {
                        media,
                        network: wifi,
                    })
                    .await;
                let _ = bluetooth
                    .send(SystemCommand::SetInterest {
                        media,
                        network: wifi,
                    })
                    .await;
                let _ = mpris
                    .send(SystemCommand::SetInterest {
                        media,
                        network: wifi,
                    })
                    .await;
                true
            }
        };
        if !sent || closing {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_reach_their_actors() {
        runtime::block_on(async {
            let (clock_tx, clock_rx) = async_channel::bounded(4);
            let (backlight_tx, backlight_rx) = async_channel::bounded(4);
            let (audio_tx, audio_rx) = async_channel::bounded(4);
            let (power_tx, power_rx) = async_channel::bounded(4);
            let (network_tx, _network_rx) = async_channel::bounded(4);
            let (bluetooth_tx, _bluetooth_rx) = async_channel::bounded(4);
            let (mpris_tx, _mpris_rx) = async_channel::bounded(4);
            let (trash_tx, trash_rx) = async_channel::bounded(4);
            let (facts_tx, facts_rx) = async_channel::bounded(4);
            let (resources_tx, _resources_rx) = async_channel::bounded(4);
            let (commands, rx) = async_channel::bounded(4);
            runtime::spawn(
                "test-router",
                route(
                    rx,
                    clock_tx,
                    backlight_tx,
                    audio_tx,
                    power_tx,
                    network_tx,
                    bluetooth_tx,
                    mpris_tx,
                    trash_tx,
                    facts_tx,
                    resources_tx,
                ),
            );
            commands
                .send(SystemCommand::SetClockSeconds(true))
                .await
                .unwrap();
            assert!(matches!(
                clock_rx.recv().await,
                Ok(ClockCommand::SetSeconds(true))
            ));
            commands
                .send(SystemCommand::Backlight(BacklightCommand::Set {
                    output: "eDP-1".into(),
                    value: 0.5,
                }))
                .await
                .unwrap();
            assert!(matches!(
                backlight_rx.recv().await,
                Ok(SystemCommand::Backlight(BacklightCommand::Set { .. }))
            ));
            commands
                .send(SystemCommand::Audio(AudioCommand::SetVolume(0.5)))
                .await
                .unwrap();
            assert!(matches!(
                audio_rx.recv().await,
                Ok(SystemCommand::Audio(AudioCommand::SetVolume(0.5)))
            ));
            commands
                .send(SystemCommand::Power(PowerCommand::SetChargeLimit(80)))
                .await
                .unwrap();
            assert!(matches!(
                power_rx.recv().await,
                Ok(SystemCommand::Power(PowerCommand::SetChargeLimit(80)))
            ));
            commands
                .send(SystemCommand::Trash(TrashCommand::Empty))
                .await
                .unwrap();
            assert!(matches!(
                trash_rx.recv().await,
                Ok(SystemCommand::Trash(TrashCommand::Empty))
            ));
            commands.send(SystemCommand::Facts).await.unwrap();
            assert!(matches!(facts_rx.recv().await, Ok(SystemCommand::Facts)));
        });
    }
}
