//! Power-profile confirmation without a real platform backend.
use std::collections::HashMap;

use gpui::TestAppContext;

use super::{testing, Action};
use crate::power::PowerProfile;
use crate::services::system::{PowerState, SystemUpdate};

fn power(profile: PowerProfile, settled: bool) -> SystemUpdate {
    SystemUpdate::Power(PowerState {
        profile: Some(profile),
        profiles: PowerProfile::ALL.to_vec(),
        settled,
        ..Default::default()
    })
}

#[gpui::test]
fn a_stale_update_cannot_undo_a_power_switch(cx: &mut TestAppContext) {
    let host = cx.update(|cx| testing::test_host(cx, Default::default(), HashMap::new()));
    host.update(cx, |host, cx| {
        host.system.power_profile = Some(PowerProfile::Balanced);
        host.system.power_profiles = PowerProfile::ALL.to_vec();
        host.handle(Action::PowerProfile(PowerProfile::Performance), cx);
    });
    host.read_with(cx, |host, _| {
        assert_eq!(
            host.system.power_profile,
            Some(PowerProfile::Balanced),
            "the accent fill waits for confirmation"
        );
        assert_eq!(
            host.power_profile_pending,
            Some(PowerProfile::Performance),
            "the click starts a pending switch"
        );
    });

    // A probe that still sees the old mode must not change the confirmed mode
    // while the switch is in flight.
    host.update(cx, |host, cx| {
        host.service_event(
            crate::services::Event::System(power(PowerProfile::Balanced, false)),
            cx,
        );
    });
    host.read_with(cx, |host, _| {
        assert_eq!(host.system.power_profile, Some(PowerProfile::Balanced));
        assert_eq!(
            host.power_profile_pending,
            Some(PowerProfile::Performance)
        );
    });

    // The actor's read-back after the command settles the switch and only now
    // paints the chosen button.
    host.update(cx, |host, cx| {
        host.service_event(
            crate::services::Event::System(power(PowerProfile::Performance, true)),
            cx,
        );
    });
    host.read_with(cx, |host, _| {
        assert_eq!(
            host.system.power_profile,
            Some(PowerProfile::Performance)
        );
        assert!(host.power_profile_pending.is_none());
    });
}

#[gpui::test]
fn a_failed_switch_reads_back_the_old_profile(cx: &mut TestAppContext) {
    let host = cx.update(|cx| testing::test_host(cx, Default::default(), HashMap::new()));
    host.update(cx, |host, cx| {
        host.system.power_profile = Some(PowerProfile::Balanced);
        host.system.power_profiles = PowerProfile::ALL.to_vec();
        host.handle(Action::PowerProfile(PowerProfile::Performance), cx);
    });
    host.read_with(cx, |host, _| {
        assert_eq!(host.system.power_profile, Some(PowerProfile::Balanced));
        assert_eq!(
            host.power_profile_pending,
            Some(PowerProfile::Performance)
        );
    });

    // The platform never left balanced, so the settled read-back restores the
    // real state and never paints the requested fill.
    host.update(cx, |host, cx| {
        host.service_event(
            crate::services::Event::System(power(PowerProfile::Balanced, true)),
            cx,
        );
    });
    host.read_with(cx, |host, _| {
        assert_eq!(host.system.power_profile, Some(PowerProfile::Balanced));
        assert!(host.power_profile_pending.is_none());
    });
}
