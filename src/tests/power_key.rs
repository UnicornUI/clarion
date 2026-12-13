use std::time::Duration;

use super::*;

#[test]
fn power_key_is_ignored_around_sleep() {
    let mut f = Fixture::new();
    assert!(!f.clarion().should_ignore_power_key());

    // Asleep: ignore until resume.
    f.clarion().ignore_power_key_until = Some(Duration::MAX);
    assert!(f.clarion().should_ignore_power_key());

    // Just woke up: still inside the grace window.
    f.clarion().ignore_power_key_until =
        Some(crate::utils::get_monotonic_time() + Duration::from_secs(1));
    assert!(f.clarion().should_ignore_power_key());

    // Grace window elapsed.
    f.clarion().ignore_power_key_until =
        Some(crate::utils::get_monotonic_time() - Duration::from_secs(1));
    assert!(!f.clarion().should_ignore_power_key());
}
