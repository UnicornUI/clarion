//! Wall-clock actor: emits the clock/date at the next second or minute
//! boundary, whichever the preference asks for.

use std::time::Duration;

use async_channel::{Receiver, Sender};
use chrono::{Datelike, Timelike};
use futures::FutureExt as _;

use super::{ClockState, SystemUpdate};
use crate::services::{runtime, Event};

pub enum ClockCommand {
    SetSeconds(bool),
    Shutdown,
}

/// Starts the clock actor and returns its command sender.
pub fn start(events: Sender<Event>, initial_seconds: bool) -> Sender<ClockCommand> {
    let (tx, rx) = async_channel::bounded(8);
    runtime::spawn("system-clock", run(events, rx, initial_seconds));
    tx
}

/// The wait until the displayed label changes.
fn clock_wait(now: chrono::DateTime<chrono::Local>, seconds: bool) -> Duration {
    if seconds {
        Duration::from_secs(1)
    } else {
        Duration::from_secs(60 - u64::from(now.second()))
    }
}

fn label(now: chrono::DateTime<chrono::Local>, seconds: bool) -> String {
    if seconds {
        now.format("%H:%M:%S").to_string()
    } else {
        now.format("%H:%M").to_string()
    }
}

fn weekday(now: chrono::DateTime<chrono::Local>) -> &'static str {
    ["周一", "周二", "周三", "周四", "周五", "周六", "周日"]
        [Datelike::weekday(&now).num_days_from_monday() as usize]
}

async fn run(events: Sender<Event>, commands: Receiver<ClockCommand>, mut seconds: bool) {
    let mut last = String::new();
    loop {
        crate::diagnostics::service_wake("clock");
        let now = chrono::Local::now();
        let label = label(now, seconds);
        if label != last {
            last = label;
            let update = SystemUpdate::Clock(ClockState {
                clock: now.format("%H:%M:%S").to_string(),
                date: format!("{} {}", now.format("%m月%d日"), weekday(now)),
                today: Some(now.date_naive()),
            });
            if events.send(Event::System(update)).await.is_err() {
                return;
            }
        }
        let wait = clock_wait(now, seconds);
        let timer = runtime::sleep(wait);
        let command = commands.recv();
        futures::pin_mut!(timer, command);
        futures::select_biased! {
            command = command.fuse() => match command {
                Ok(ClockCommand::Shutdown) | Err(_) => return,
                Ok(ClockCommand::SetSeconds(value)) => seconds = value,
            },
            _ = timer.fuse() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_wait_hits_the_next_second_or_minute() {
        use chrono::TimeZone as _;
        let at = |second| {
            chrono::Local
                .with_ymd_and_hms(2026, 1, 1, 12, 34, second)
                .unwrap()
        };
        assert_eq!(clock_wait(at(0), false), Duration::from_secs(60));
        assert_eq!(clock_wait(at(59), false), Duration::from_secs(1));
        assert_eq!(clock_wait(at(0), true), Duration::from_secs(1));
    }

    #[test]
    fn labels_change_at_the_minute_and_the_second() {
        use chrono::TimeZone as _;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 1, 1, 12, 34, 0)
            .unwrap();
        assert_eq!(label(now, false), "12:34");
        assert_eq!(label(now, true), "12:34:00");
    }
}
