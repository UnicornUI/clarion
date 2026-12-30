//! The shell's background deadline scheduler.
//!
//! The old loop woke the Host every 150 ms whether or not anything was due.
//! Instead, `Host::next_wake` names the first instant some periodic work is
//! needed (startup readiness, autohide, an in-flight launch, `--quit-after`,
//! a failed minimize-target send), and the loop sleeps until then or until a
//! state change signals it. With nothing pending the shell parks: no timer,
//! no wakeup, no repaint.

use std::time::{Duration, Instant};

/// A gap longer than this means the process was suspended; the first tick
/// after it refreshes every surface once.
pub(crate) const RESUME_GAP: Duration = Duration::from_secs(2);
/// How often startup re-checks whether the wallpaper and chrome are ready.
pub(crate) const STARTUP_POLL: Duration = Duration::from_millis(150);
/// Idle time before an auto-hiding Dock slides away.
pub(crate) const DOCK_AUTOHIDE_DELAY: Duration = Duration::from_millis(850);
/// Retry cadence for minimize targets the compositor refused (the old tick).
pub(crate) const TARGET_RETRY: Duration = Duration::from_millis(150);
/// How long a launch keeps its opening-animation timestamp.
pub(crate) const LAUNCH_MEMORY: Duration = Duration::from_secs(1);
/// Idle time before returning freed heap pages to the kernel once.
pub(crate) const IDLE_TRIM_DELAY: Duration = Duration::from_secs(30);

/// The periodic work the Host may owe at some instant.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WakeInputs {
    pub targets_pending: bool,
    pub ready: bool,
    pub dock_auto_hide: bool,
    pub auto_hidden: bool,
    pub dock_hover: bool,
    pub panel_open: bool,
    /// When the pointer last acted; autohide and `--quit-after` count from it.
    pub idle_since: Instant,
    /// The earliest in-flight launch, if any.
    pub launch: Option<Instant>,
    /// `--quit-after` seconds, counted from `idle_since`.
    pub quit_after: Option<u64>,
    /// One-shot allocator trim deadline after the last host activity.
    pub trim_due: Option<Instant>,
}

/// The first instant any periodic work is due, or `None` when the shell can
/// sleep until a state change wakes it.
pub(crate) fn wake_deadline(inputs: &WakeInputs, now: Instant) -> Option<Instant> {
    let mut next: Option<Instant> = None;
    let mut merge = |at: Instant| {
        next = Some(next.map_or(at, |current: Instant| current.min(at)));
    };

    if inputs.targets_pending {
        merge(now + TARGET_RETRY);
    }
    if !inputs.ready {
        merge(now + STARTUP_POLL);
    }
    if inputs.dock_auto_hide && !inputs.auto_hidden && !inputs.dock_hover && !inputs.panel_open {
        merge(inputs.idle_since + DOCK_AUTOHIDE_DELAY);
    }
    if let Some(started) = inputs.launch {
        merge(started + LAUNCH_MEMORY);
    }
    if let Some(seconds) = inputs.quit_after {
        merge(inputs.idle_since + Duration::from_secs(seconds));
    }
    if let Some(trim_due) = inputs.trim_due {
        merge(trim_due);
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(now: Instant) -> WakeInputs {
        WakeInputs {
            targets_pending: false,
            ready: true,
            dock_auto_hide: false,
            auto_hidden: false,
            dock_hover: false,
            panel_open: false,
            idle_since: now,
            launch: None,
            quit_after: None,
            trim_due: None,
        }
    }

    #[test]
    fn an_idle_shell_parks() {
        let now = Instant::now();
        assert_eq!(wake_deadline(&inputs(now), now), None);
    }

    #[test]
    fn pending_targets_retry_on_the_old_tick_cadence() {
        let now = Instant::now();
        let mut inputs = inputs(now);
        inputs.targets_pending = true;
        assert_eq!(wake_deadline(&inputs, now), Some(now + TARGET_RETRY));
    }

    #[test]
    fn startup_polls_until_chrome_is_ready() {
        let now = Instant::now();
        let mut inputs = inputs(now);
        inputs.ready = false;
        assert_eq!(wake_deadline(&inputs, now), Some(now + STARTUP_POLL));
    }

    #[test]
    fn autohide_fires_from_idle_since() {
        let now = Instant::now();
        let mut inputs = inputs(now);
        inputs.dock_auto_hide = true;
        inputs.idle_since = now - Duration::from_millis(200);
        assert_eq!(
            wake_deadline(&inputs, now),
            Some(inputs.idle_since + DOCK_AUTOHIDE_DELAY)
        );
    }

    #[test]
    fn hover_an_open_panel_or_an_hidden_dock_cancels_autohide() {
        let now = Instant::now();
        let mut inputs = inputs(now);
        inputs.dock_auto_hide = true;
        inputs.dock_hover = true;
        assert_eq!(wake_deadline(&inputs, now), None);
        inputs.dock_hover = false;
        inputs.panel_open = true;
        assert_eq!(wake_deadline(&inputs, now), None);
        inputs.panel_open = false;
        inputs.auto_hidden = true;
        assert_eq!(wake_deadline(&inputs, now), None);
    }

    #[test]
    fn the_earliest_deadline_wins() {
        let now = Instant::now();
        let mut inputs = inputs(now);
        inputs.launch = Some(now - Duration::from_millis(500));
        inputs.quit_after = Some(60);
        assert_eq!(
            wake_deadline(&inputs, now),
            Some(inputs.launch.unwrap() + LAUNCH_MEMORY)
        );
    }

    #[test]
    fn quit_after_counts_idle_time() {
        let now = Instant::now();
        let mut inputs = inputs(now);
        inputs.idle_since = now - Duration::from_secs(30);
        inputs.quit_after = Some(60);
        assert_eq!(
            wake_deadline(&inputs, now),
            Some(inputs.idle_since + Duration::from_secs(60))
        );
    }

    #[test]
    fn pending_idle_trim_wakes_once_then_parks() {
        let now = Instant::now();
        let mut inputs = inputs(now);
        inputs.trim_due = Some(now + IDLE_TRIM_DELAY);
        assert_eq!(wake_deadline(&inputs, now), Some(now + IDLE_TRIM_DELAY));
        inputs.trim_due = None;
        assert_eq!(wake_deadline(&inputs, now + IDLE_TRIM_DELAY), None);
    }
}
