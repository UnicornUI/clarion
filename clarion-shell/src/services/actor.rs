//! Shared plumbing for service actors: a command envelope, signal streams and
//! the command/debounced-signal/fallback wake loop.
//!
//! Ported from Mandara's `mandara-services/src/actor.rs`, keeping Clarion's
//! zbus 5.19 and `futures` 0.3.

use std::time::Duration;

use async_channel::Receiver;
use futures::{FutureExt as _, StreamExt as _};
use zbus::Connection;
use zbus::proxy::{Builder, CacheProperties};

pub enum Wake<C> {
    Command(C),
    Refresh,
    Closed,
}

/// Signals buffered per subscription before back-pressure.
#[allow(dead_code)] // Plan 2/3 D-Bus actors
pub const SIGNAL_QUEUE: usize = 512;

/// A stream of every signal sent by `sender` (a well-known name).
///
/// The name is resolved to the unique name that currently owns it before the
/// match rule is built. zbus's client-side matching cannot compare well-known
/// senders (`BusName::WellKnown(_) => ()` in `MatchRule::matches`), and every
/// subscription on one connection is offered any message the bus delivered for
/// *another* subscription on that connection. With a well-known rule, all
/// system-bus actors sharing a connection wake for each other's signals (and a
/// missing service turns the rule into a catch-all).
///
/// A name that has no owner yields a stream that never wakes: the actor's
/// fallback refresh still picks the service up after it starts.
#[allow(dead_code)] // Plan 2/3 D-Bus actors
pub async fn signals_from(
    conn: &Connection,
    sender: &str,
) -> zbus::Result<futures::stream::BoxStream<'static, zbus::Result<zbus::Message>>> {
    use futures::StreamExt as _;

    let owner = match zbus::fdo::DBusProxy::new(conn).await {
        Ok(proxy) => proxy
            .get_name_owner(zbus::names::BusName::try_from(sender)?)
            .await
            .ok(),
        Err(_) => None,
    };
    let Some(owner) = owner else {
        return Ok(futures::stream::pending().boxed());
    };
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(owner)?
        .build();
    let stream = zbus::MessageStream::for_match_rule(rule, conn, Some(SIGNAL_QUEUE)).await?;
    Ok(stream.boxed())
}

/// Drops every signal already queued; one re-read covers them all.
#[allow(dead_code)] // Plan 2/3 D-Bus actors
pub fn drain_signals<S: futures::Stream + Unpin>(stream: &mut S) {
    while stream.next().now_or_never().flatten().is_some() {}
}

/// An uncached dynamic proxy (callers re-read deliberately).
#[allow(dead_code)] // Plan 2/3 D-Bus actors
pub async fn proxy<'a>(
    conn: &Connection,
    dest: &'a str,
    path: &'a str,
    iface: &'a str,
) -> zbus::Result<zbus::Proxy<'a>> {
    Builder::<zbus::Proxy<'a>>::new(conn)
        .destination(dest)?
        .path(path)?
        .interface(iface)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

/// Like [`next_wake`], but while `active` is false the actor sleeps on its
/// command channel only: signals and the fallback timer do not wake it.
pub async fn next_wake_when_active<C, S>(
    label: &'static str,
    signals: &mut S,
    commands: &Receiver<C>,
    debounce: Duration,
    fallback: Duration,
    active: bool,
) -> Wake<C>
where
    S: futures::Stream + Unpin,
{
    if active {
        return next_wake(label, signals, commands, debounce, fallback).await;
    }
    match commands.recv().await {
        Ok(command) => Wake::Command(command),
        Err(_) => Wake::Closed,
    }
}

/// Waits for a command, a burst of signals (then `debounce` so the burst is
/// one re-read), or the `fallback` deadline. A finished signal stream
/// degrades to the fallback instead of spinning.
pub async fn next_wake<C, S>(
    label: &'static str,
    signals: &mut S,
    commands: &Receiver<C>,
    debounce: Duration,
    fallback: Duration,
) -> Wake<C>
where
    S: futures::Stream + Unpin,
{
    crate::diagnostics::service_wake(label);
    enum Ready<C> {
        Command(Result<C, async_channel::RecvError>),
        Wait(Duration),
    }
    let ready = futures::select_biased! {
        command = commands.recv().fuse() => Ready::Command(command),
        signal = signals.next().fuse() => {
            Ready::Wait(if signal.is_some() { debounce } else { fallback })
        }
        _ = futures::FutureExt::fuse(async_io::Timer::after(fallback)) => Ready::Wait(Duration::ZERO),
    };
    match ready {
        Ready::Command(Ok(command)) => Wake::Command(command),
        Ready::Command(Err(_)) => Wake::Closed,
        Ready::Wait(wait) if wait.is_zero() => Wake::Refresh,
        Ready::Wait(wait) => futures::select_biased! {
            command = commands.recv().fuse() => match command {
                Ok(command) => Wake::Command(command),
                Err(_) => Wake::Closed,
            },
            _ = futures::FutureExt::fuse(async_io::Timer::after(wait)) => Wake::Refresh,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not part of CI: proves a subscription only wakes for its own sender.
    /// `cargo test -p clarion-shell -- --ignored signal_rule_probe --nocapture`
    #[test]
    #[ignore]
    fn signal_rule_probe() {
        use futures::StreamExt as _;
        crate::services::runtime::block_on(async {
            let connection = zbus::Connection::system().await.unwrap();
            let dbus = zbus::fdo::DBusProxy::new(&connection).await.unwrap();
            let wanted = ["org.freedesktop.UPower", "org.freedesktop.NetworkManager"];
            let mut streams = Vec::new();
            for sender in wanted {
                let owner = dbus
                    .get_name_owner(zbus::names::BusName::try_from(sender).unwrap())
                    .await
                    .map(|owner| owner.to_string())
                    .unwrap_or_default();
                let stream = signals_from(&connection, sender).await.unwrap();
                streams.push(
                    stream
                        .filter_map(move |message| {
                            let owner = owner.clone();
                            async move {
                                message.ok().map(|message| {
                                    let from = message
                                        .header()
                                        .sender()
                                        .map(|sender| sender.to_string())
                                        .unwrap_or_default();
                                    (sender, owner != from)
                                })
                            }
                        })
                        .boxed(),
                );
            }
            let mut all = futures::stream::select_all(streams);
            let mut foreign = 0;
            let mut total = 0;
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_secs(15) {
                if let Some((sender, mismatched)) = crate::services::runtime::timeout(
                    std::time::Duration::from_millis(500),
                    all.next(),
                )
                .await
                .flatten()
                {
                    total += 1;
                    foreign += u32::from(mismatched);
                    println!("{sender} mismatched={mismatched}");
                }
            }
            println!("messages={total} foreign={foreign}");
        });
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        crate::services::runtime::block_on(future)
    }

    #[test]
    fn a_command_wins_over_the_fallback() {
        block_on(async {
            let (tx, rx) = async_channel::bounded(1);
            tx.send(7).await.unwrap();
            let mut signals = futures::stream::pending::<()>();
            let wake = next_wake(
                "test",
                &mut signals,
                &rx,
                Duration::from_millis(10),
                Duration::from_secs(60),
            )
            .await;
            assert!(matches!(wake, Wake::Command(7)));
        });
    }

    #[test]
    fn a_closed_command_channel_closes_the_actor() {
        block_on(async {
            let (tx, rx) = async_channel::bounded::<()>(1);
            drop(tx);
            let mut signals = futures::stream::pending::<()>();
            let wake = next_wake(
                "test",
                &mut signals,
                &rx,
                Duration::from_millis(10),
                Duration::from_millis(20),
            )
            .await;
            assert!(matches!(wake, Wake::Closed));
        });
    }

    #[test]
    fn the_fallback_fires_without_a_command_or_signal() {
        block_on(async {
            let (_tx, rx) = async_channel::bounded::<()>(1);
            let mut signals = futures::stream::pending::<()>();
            let wake = next_wake(
                "test",
                &mut signals,
                &rx,
                Duration::from_millis(10),
                Duration::from_millis(20),
            )
            .await;
            assert!(matches!(wake, Wake::Refresh));
        });
    }

    #[test]
    fn an_inactive_actor_ignores_fallback_and_signals_until_a_command() {
        block_on(async {
            let (tx, rx) = async_channel::bounded::<i32>(1);
            let mut signals = futures::stream::iter([()]);
            let waiter = async {
                next_wake_when_active(
                    "test-inactive",
                    &mut signals,
                    &rx,
                    Duration::from_millis(1),
                    Duration::from_millis(2),
                    false,
                )
                .await
            };
            let wake = crate::services::runtime::timeout(Duration::from_millis(30), waiter)
                .await;
            assert!(wake.is_none(), "inactive actors must not wake on fallback or signals");
            tx.send(9).await.unwrap();
            let waiter = async {
                next_wake_when_active(
                    "test-inactive",
                    &mut signals,
                    &rx,
                    Duration::from_millis(1),
                    Duration::from_millis(2),
                    false,
                )
                .await
            };
            assert!(matches!(
                crate::services::runtime::timeout(Duration::from_millis(30), waiter).await,
                Some(Wake::Command(9))
            ));
        });
    }
}
