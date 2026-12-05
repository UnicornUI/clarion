use std::time::Duration;

pub(crate) const DESKTOP_BEAT: Duration = Duration::from_millis(500);
pub(crate) const DESKTOP_FALLBACK: Duration = Duration::from_millis(750);
pub(crate) const CHROME_REVEAL: Duration = Duration::from_millis(700);
pub(crate) const STARTUP_SCAN_DELAY: Duration = Duration::from_millis(1200);
pub(crate) const CHROME_FALLBACK: Duration = Duration::from_millis(900);
pub(crate) const BUS_READY_WAIT: Duration = Duration::from_millis(150);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_delay_covers_the_visible_startup_beat() {
        assert_eq!(DESKTOP_BEAT + CHROME_REVEAL, STARTUP_SCAN_DELAY);
    }
}
