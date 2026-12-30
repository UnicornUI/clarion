//! One async runtime for every service actor.
//!
//! Ported from Mandara's `mandara-services/src/runtime.rs`, adapted to
//! Clarion's zbus 5.19: two named worker threads drive one
//! `async-executor`; shared session/system connections run their zbus
//! executor on the same runtime; blocking work moves to short-lived threads.
//!
//! Some helpers are used by the Plan 2/3 D-Bus actors and by tests only.
#![allow(dead_code)]

use std::future::Future;
use std::sync::Once;
use std::time::Duration;

use async_executor::Executor;
use async_lock::Mutex;
use zbus::Connection;

/// Executor threads. Two, so one slow task can never freeze every service.
pub const WORKER_THREADS: usize = 2;
/// Messages a shared connection queues per stream.
pub const SHARED_MAX_QUEUED: usize = 256;
/// Thread-name prefix of the executor threads.
const WORKER_NAME: &str = "clarion-svc";
/// Name of the short-lived threads [`unblock`] runs work on.
const UNBLOCK_NAME: &str = "clarion-unblock";

static EXECUTOR: Executor<'static> = Executor::new();
static START: Once = Once::new();
static SESSION: Mutex<Option<Connection>> = Mutex::new(None);
static SYSTEM: Mutex<Option<Connection>> = Mutex::new(None);

fn start_workers() {
    START.call_once(|| {
        for i in 0..WORKER_THREADS {
            let _ = std::thread::Builder::new()
                .name(format!("{WORKER_NAME}-{i}"))
                .spawn(|| {
                    async_io::block_on(EXECUTOR.run(std::future::pending::<()>()))
                });
        }
    });
}

/// Runs `future` on the shared service runtime (detached).
pub fn spawn<F>(name: &'static str, future: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    start_workers();
    EXECUTOR
        .spawn(async move {
            use futures::FutureExt as _;
            if std::panic::AssertUnwindSafe(future).catch_unwind().await.is_err() {
                eprintln!("service {name} panicked");
            }
        })
        .detach();
}

/// Runs blocking `f` on a thread of its own and awaits its result.
pub async fn unblock<T, F>(f: F) -> T
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = futures::channel::oneshot::channel();
    let job = std::sync::Arc::new(std::sync::Mutex::new(Some((f, tx))));
    let run = {
        let job = job.clone();
        move || {
            let taken = job.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some((f, tx)) = taken {
                let _ = tx.send(f());
            }
        }
    };
    if std::thread::Builder::new().name(UNBLOCK_NAME.into()).spawn(run).is_err() {
        let taken = job.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some((f, _)) = taken {
            return blocking::unblock(f).await;
        }
    }
    match rx.await {
        Ok(value) => value,
        Err(_) => panic!("unblock: the blocking task panicked"),
    }
}

/// An async sleep on the shared reactor.
pub async fn sleep(duration: Duration) {
    async_io::Timer::after(duration).await;
}

/// Runs `future` for at most `duration`; `None` when the time ran out.
pub async fn timeout<T>(duration: Duration, future: impl Future<Output = T>) -> Option<T> {
    use futures::FutureExt as _;
    let future = future.fuse();
    let timer = async_io::Timer::after(duration).fuse();
    futures::pin_mut!(future, timer);
    futures::select! {
        value = future => Some(value),
        _ = timer => None,
    }
}

/// Drives a connection built without its internal executor.
fn drive(conn: &Connection) {
    let executor = conn.executor().clone();
    spawn("zbus-connection", async move {
        loop {
            crate::diagnostics::service_wake("zbus");
            executor.tick().await;
            if executor.is_empty() {
                break;
            }
        }
    });
}

/// Builds a connection that runs on this runtime (no zbus thread).
pub async fn connect(builder: zbus::connection::Builder<'_>) -> zbus::Result<Connection> {
    start_workers();
    let conn = builder.internal_executor(false).build().await?;
    drive(&conn);
    Ok(conn)
}

async fn shared(
    slot: &Mutex<Option<Connection>>,
    builder: fn() -> zbus::Result<zbus::connection::Builder<'static>>,
) -> zbus::Result<Connection> {
    let mut cached = slot.lock().await;
    if let Some(conn) = cached.as_ref().filter(|conn| !conn.is_closed()) {
        return Ok(conn.clone());
    }
    let conn = connect(builder()?.max_queued(SHARED_MAX_QUEUED)).await?;
    *cached = Some(conn.clone());
    Ok(conn)
}

/// The shared session-bus connection.
pub async fn session() -> zbus::Result<Connection> {
    shared(&SESSION, zbus::connection::Builder::session).await
}

/// The shared system-bus connection.
pub async fn system() -> zbus::Result<Connection> {
    shared(&SYSTEM, zbus::connection::Builder::system).await
}

/// Blocks a non-runtime thread on `future` (tests and CLI helpers only).
pub fn block_on<T>(future: impl Future<Output = T>) -> T {
    async_io::block_on(future)
}

/// Exponentially growing retry delays for a service that keeps failing.
#[derive(Clone, Copy, Debug)]
pub struct Backoff {
    initial: Duration,
    max: Duration,
    next: Duration,
}

impl Backoff {
    pub const fn new(initial: Duration, max: Duration) -> Self {
        Self {
            initial,
            max,
            next: initial,
        }
    }

    pub fn next_delay(&mut self) -> Duration {
        let delay = self.next;
        self.next = (self.next * 2).min(self.max);
        delay
    }

    pub fn reset(&mut self) {
        self.next = self.initial;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn spawned_tasks_run_and_unblock_returns() {
        let (tx, rx) = async_channel::bounded(1);
        spawn("test", async move {
            let value = unblock(|| 21 * 2).await;
            let _ = tx.send(value).await;
        });
        assert_eq!(block_on(rx.recv()).ok(), Some(42));
    }

    #[test]
    fn backoff_doubles_up_to_its_cap_and_resets() {
        let mut backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(5));
        let delays: Vec<u64> = (0..5).map(|_| backoff.next_delay().as_secs()).collect();
        assert_eq!(delays, [1, 2, 4, 5, 5]);
        backoff.reset();
        assert_eq!(backoff.next_delay(), Duration::from_secs(1));
    }

    #[test]
    fn timeout_cuts_off_a_hung_future() {
        let hung = block_on(timeout(
            Duration::from_millis(20),
            std::future::pending::<()>(),
        ));
        assert_eq!(hung, None);
        assert_eq!(
            block_on(timeout(Duration::from_secs(5), async { 7 })),
            Some(7)
        );
    }
}
