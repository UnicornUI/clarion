//! One-shot machine facts for the About card.

use async_channel::{Receiver, Sender};

use super::{SystemCommand, SystemUpdate};
use crate::backend;
use crate::preferences::Environment;
use crate::services::{runtime, Event};

pub fn start(events: Sender<Event>, environment: Environment) -> Sender<SystemCommand> {
    let (commands, incoming) = async_channel::bounded(4);
    runtime::spawn("system-facts", run(events, incoming, environment));
    commands
}

async fn run(
    events: Sender<Event>,
    commands: Receiver<SystemCommand>,
    environment: Environment,
) {
    loop {
        crate::diagnostics::service_wake("facts");
        let environment = environment.clone();
        let facts = runtime::unblock(move || backend::collect_system_facts(&environment)).await;
        let _ = events.send(Event::System(SystemUpdate::Facts(facts))).await;
        match commands.recv().await {
            Ok(SystemCommand::Facts) => {}
            Ok(SystemCommand::Shutdown) | Err(_) => return,
            Ok(_) => {}
        }
    }
}
