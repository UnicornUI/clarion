use smithay::utils::{Logical, Point, Rectangle, Size};

use super::rail::{rail_geometry, RailGeometry};
use super::*;

#[test]
fn card_privacy_follows_the_block_out_rule_and_the_target() {
    use clarion_config::{BlockOutFrom, BlockOutTarget};
    use crate::render_helpers::RenderTarget;

    assert_eq!(card_privacy(None, RenderTarget::ScreenCapture), CardPrivacy::Normal);

    let fill = Some(BlockOutFrom::fill(BlockOutTarget::ScreenCapture));
    assert_eq!(card_privacy(fill, RenderTarget::ScreenCapture), CardPrivacy::Fill);
    assert_eq!(card_privacy(fill, RenderTarget::Output), CardPrivacy::Normal);

    let hide = Some(BlockOutFrom::hide(BlockOutTarget::ScreenCapture));
    assert_eq!(card_privacy(hide, RenderTarget::ScreenCapture), CardPrivacy::Hide);

    let screencast = Some(BlockOutFrom::fill(BlockOutTarget::Screencast));
    assert_eq!(
        card_privacy(screencast, RenderTarget::ScreenCapture),
        CardPrivacy::Normal
    );
    assert_eq!(card_privacy(screencast, RenderTarget::Screencast), CardPrivacy::Fill);
}

#[test]
fn unfocused_card_uses_the_first_members_privacy_identity() {
    let members = [41, 42];
    let hidden = 41;
    let front = resolved_card_front(None, &members);
    assert_eq!(front, Some(hidden));
    assert_eq!(resolved_card_front(Some(99), &members), Some(hidden));
    assert_eq!(resolved_card_front(Some(42), &members), Some(42));
    assert_eq!(resolved_card_front(None, &[]), None);
}

#[test]
fn resolved_card_privacy_uses_the_sampled_member_rule() {
    use clarion_config::{BlockOutFrom, BlockOutTarget};

    let members = [1, 2];
    let hide = BlockOutFrom::hide(BlockOutTarget::ScreenCapture);
    let fill = BlockOutFrom::fill(BlockOutTarget::ScreenCapture);

    assert_eq!(
        resolved_card_privacy(None, &members, |id| (id == 1).then_some(hide)),
        CardPrivacy::Hide,
    );
    assert_eq!(
        resolved_card_privacy(None, &members, |id| (id == 1).then_some(fill)),
        CardPrivacy::Fill,
    );
    assert_eq!(
        resolved_card_privacy(Some(2), &members, |id| (id == 1).then_some(hide)),
        CardPrivacy::Normal,
    );
}

fn tuning() -> StageRailTuning {
    StageRailTuning::default()
}

#[test]
fn the_workspace_flight_is_eight_hundred_milliseconds() {
    assert_eq!(tuning().fly_ms, 800);
}

fn area(height: f64) -> Rectangle<f64, Logical> {
    Rectangle::from_size(Size::from((1280., height)))
}

#[test]
fn an_outgoing_flight_slows_then_accelerates_into_the_rail() {
    let flight = WorkspaceFlight {
        core_id: 1,
        from: Rectangle::new(Point::from((100., 100.)), size(100., 80.)),
        to: Rectangle::new(Point::from((20., 240.)), size(20., 16.)),
        from_angle: 0.,
        to_angle: -0.6,
        incoming: false,
        workspace: Some(1),
        returning: false,
        members: Vec::new(),
    };
    let (start, _) = flight_pose(&flight, 0.);
    assert_eq!(start, flight.from);

    let (threshold, angle) = flight_pose(&flight, WORKSPACE_FLIGHT_PHASE);
    assert!((threshold.size.w - flight.to.size.w * WORKSPACE_FLIGHT_OVERSHOOT).abs() < 0.01);
    assert!((threshold.size.h - flight.to.size.h * WORKSPACE_FLIGHT_OVERSHOOT).abs() < 0.01);
    let from_pivot = flight_pivot(flight.from);
    let to_pivot = flight_pivot(flight.to);
    let actual_pivot = flight_pivot(threshold);
    let straight =
        from_pivot + (to_pivot - from_pivot).upscale(WORKSPACE_FLIGHT_PHASE.powi(3));
    assert!(
        actual_pivot.x > to_pivot.x && actual_pivot.x < from_pivot.x,
        "the pivot moves left slowly during the shrink, not only at the end"
    );
    assert!(
        (actual_pivot.y - straight.y).abs() > 0.5,
        "the flight follows a curve, not the straight pivot line"
    );
    let (moving, _) = flight_pose(&flight, 0.9);
    assert!(
        flight_pivot(moving).x < actual_pivot.x - 1.,
        "the pivot accelerates into the rail"
    );
    assert!((angle + 0.6 * WORKSPACE_FLIGHT_PHASE.powi(3)).abs() < 0.01);

    let slow_speed = WORKSPACE_FLIGHT_PHASE.powi(3) / WORKSPACE_FLIGHT_PHASE;
    let fast_speed = (1. - WORKSPACE_FLIGHT_PHASE.powi(3)) / (1. - WORKSPACE_FLIGHT_PHASE);
    assert!(
        fast_speed > slow_speed * 2.,
        "the final approach accelerates"
    );
    let slow_shrink = (flight.from.size.w - flight.to.size.w * WORKSPACE_FLIGHT_OVERSHOOT)
        / WORKSPACE_FLIGHT_PHASE;
    let fast_shrink = (flight.to.size.w * WORKSPACE_FLIGHT_OVERSHOOT - flight.to.size.w)
        / (1. - WORKSPACE_FLIGHT_PHASE);
    assert!(
        fast_shrink < slow_shrink,
        "the last 20% shrinks more slowly"
    );

    let (end, end_angle) = flight_pose(&flight, 1.);
    assert_eq!(end.loc, flight.to.loc);
    assert_eq!(end.size, flight.to.size);
    assert!((end_angle - flight.to_angle).abs() < 0.01);
}

#[test]
fn an_outgoing_flight_shrinks_around_the_middle_left_pivot() {
    let flight = WorkspaceFlight {
        core_id: 1,
        from: Rectangle::new(Point::from((100., 100.)), size(200., 100.)),
        to: Rectangle::new(Point::from((20., 240.)), size(20., 16.)),
        from_angle: 0.,
        to_angle: -0.6,
        incoming: false,
        workspace: Some(1),
        returning: false,
        members: Vec::new(),
    };
    let (pose, _) = flight_pose(&flight, 0.35);
    assert!(pose.size.w < flight.from.size.w);
    assert!(
        pose.loc.x > flight.from.loc.x + 1.,
        "the window must not stay anchored at its top-left corner: {:?} vs {:?}",
        pose.loc,
        flight.from.loc
    );
    let from_pivot = flight_pivot(flight.from);
    let to_pivot = flight_pivot(flight.to);
    let pivot = flight_pivot(pose);
    let total = to_pivot.x - from_pivot.x;
    assert!(
        total < 0.,
        "this fixture flies left, so the pivot must move left"
    );
    assert!(
        pivot.x < from_pivot.x && pivot.x > from_pivot.x + total * 0.15,
        "the pivot drifts left slowly during the shrink instead of staying fixed"
    );
}

#[test]
fn an_incoming_flight_moves_fast_before_growing_on_arrival() {
    let flight = WorkspaceFlight {
        core_id: 2,
        from: Rectangle::new(Point::from((20., 240.)), size(20., 16.)),
        to: Rectangle::new(Point::from((100., 100.)), size(100., 80.)),
        from_angle: -0.6,
        to_angle: 0.,
        incoming: true,
        workspace: None,
        returning: false,
        members: Vec::new(),
    };
    let (start, start_angle) = flight_pose(&flight, 0.);
    assert_eq!(start, flight.from);
    assert!((start_angle - flight.from_angle).abs() < 0.01);

    let (threshold, angle) = flight_pose(&flight, 1. - WORKSPACE_FLIGHT_PHASE);
    assert!((threshold.size.w - flight.from.size.w * WORKSPACE_FLIGHT_OVERSHOOT).abs() < 0.01);
    assert!((threshold.size.h - flight.from.size.h * WORKSPACE_FLIGHT_OVERSHOOT).abs() < 0.01);
    assert!(angle.abs() > 0.01, "the card is already moving upright");

    let fast_speed = (1. - (1. - WORKSPACE_FLIGHT_PHASE).powi(3)) / (1. - WORKSPACE_FLIGHT_PHASE);
    let slow_speed = (1. - WORKSPACE_FLIGHT_PHASE).powi(3) / WORKSPACE_FLIGHT_PHASE;
    assert!(
        fast_speed > slow_speed * 2.,
        "the restore moves first, then settles"
    );

    let (end, end_angle) = flight_pose(&flight, 1.);
    assert_eq!(end, flight.to);
    assert!((end_angle - flight.to_angle).abs() < 0.01);
}

fn size(w: f64, h: f64) -> Size<f64, Logical> {
    Size::from((w, h))
}

#[test]
fn terminal_pose_snaps_only_within_the_landing_window() {
    let target = Rectangle::new(Point::from((100., 200.)), size(80., 60.));
    let close = Rectangle::new(Point::from((101., 199.)), size(81., 59.));
    assert_eq!(snap_terminal_pose(close, 0.1, target, -0.4), (target, -0.4));
    // The window must cover the slowest plausible frame step near the end, so
    // the last visible flight frame is always the card's own quad.
    let just_outside = Rectangle::new(Point::from((108.5, 200.)), size(80., 60.));
    assert_eq!(
        snap_terminal_pose(just_outside, 0.1, target, -0.4),
        (just_outside, 0.1)
    );
    let far = Rectangle::new(Point::from((120., 200.)), size(80., 60.));
    assert_eq!(snap_terminal_pose(far, 0.1, target, -0.4), (far, 0.1));
}

#[test]
fn card_parts_match_the_stack_layout() {
    let slot = size(320., 200.);
    let window = size(800., 600.);
    let single = card_window_rect(slot, window, 1).unwrap();
    assert!(single.size.w <= slot.w && single.size.h <= slot.h);
    let parts = card_parts(slot, window, 1, false);
    assert!(parts.front_plate.is_none() && parts.plates.is_empty());
    assert!(parts.placeholder.is_none());

    let parts = card_parts(slot, window, 3, false);
    assert!(parts.front_plate.is_some());
    assert_eq!(parts.plates.len(), 2);

    let empty = card_parts(slot, size(0., 0.), 0, true);
    assert!(empty.placeholder.is_some());
    assert!(empty.drop_target.is_some());
    assert!(card_window_rect(slot, size(0., 0.), 0).is_none());
}

#[test]
fn solid_parts_are_one_pixel_at_double_output_scale() {
    let key = super::render::part_key(
        super::render::PartKind::Solid,
        size(1., 1.),
        2.,
        0.,
        Some([0, 0, 0, 255]),
    );
    assert_eq!(key.size_px, (1, 1));
}

#[test]
fn hovered_card_scales_rects_but_reuses_resting_part_pixels() {
    let raster = size(160., 100.);
    let rect = card_window_rect(raster, size(640., 480.), 1).unwrap();
    let grown = super::render::scale_part_rect(rect, raster, size(240., 150.));
    assert!((grown.size.w - rect.size.w * 1.5).abs() < 1e-9);
    assert!((grown.loc.y - rect.loc.y * 1.5).abs() < 1e-9);
    let key_before = super::render::part_key(super::render::PartKind::Plate, raster, 2., 12., None);
    let key_after = super::render::part_key(super::render::PartKind::Plate, raster, 2., 12., None);
    assert_eq!(key_before, key_after);
}

#[test]
fn part_cache_retires_entries_after_two_render_frames() {
    let mut cache = HashMap::new();
    let key = super::render::part_key(super::render::PartKind::Plate, size(64., 40.), 1., 8., None);
    cache.insert(key, super::render::PartTexture::default());
    cache.get_mut(&key).unwrap().last_used = 1;
    super::render::retain_recent_parts(&mut cache, 2);
    assert_eq!(cache.len(), 1);
    super::render::retain_recent_parts(&mut cache, 3);
    assert!(cache.is_empty());
}

#[test]
fn quad_cache_retires_entries_after_two_render_frames() {
    let mut cache = HashMap::from([("old", 1), ("used", 2)]);
    super::render::retain_recent_quads(&mut cache, 2);
    assert_eq!(cache.len(), 2);
    super::render::retain_recent_quads(&mut cache, 3);
    assert_eq!(cache.get("used"), Some(&2));
    assert!(!cache.contains_key("old"));
}

/// The visible bounds of the sheared card mesh, not its layout slot.
fn visual_bounds(rect: Rectangle<f64, Logical>, tuning: &StageRailTuning) -> (f64, f64) {
    let extra = rect.size.w * tuning.resting_angle.sin().abs() * tuning.shear;
    if tuning.resting_angle.sin() < 0. {
        (rect.loc.y - extra, rect.loc.y + rect.size.h)
    } else {
        (rect.loc.y, rect.loc.y + rect.size.h + extra)
    }
}

#[test]
fn cards_keep_the_window_aspect_at_the_shared_scale() {
    let windows = vec![
        (1, size(1920., 1080.)),
        (2, size(700., 1000.)),
        (3, size(1000., 700.)),
    ];
    let geometry = rail_geometry(area(800.), 1., &windows, 0., &tuning());
    assert!(!geometry.scrolling);
    let base = 800. * tuning().height_fraction;
    for (id, window) in &windows {
        let card = geometry
            .cards
            .iter()
            .find(|(card_id, _, _)| card_id == id)
            .map(|(_, rect, _)| *rect)
            .unwrap();
        assert!(
            (card.size.h - window.h * base / 800.).abs() < 0.01,
            "card {id} keeps the shared scale: {card:?}"
        );
        assert!(
            (card.size.w / card.size.h - window.w / window.h).abs() < 0.001,
            "card {id} keeps the window aspect: {card:?}"
        );
        assert!(card.size.w > 0. && card.size.h > 0.);
    }
}

#[test]
fn a_tall_strip_scrolls_and_fades_at_the_viewport_edges() {
    let windows: Vec<_> = (0..10).map(|id| (id as u64, size(1100., 700.))).collect();
    // Park one card half over the top edge: it must fade.
    let geometry = rail_geometry(area(800.), 1., &windows, -260., &tuning());
    assert!(geometry.scrolling, "ten cards exceed 70% of the height");
    assert!(
        geometry.cards.iter().any(|(_, _, alpha)| *alpha < 0.98),
        "cards crossing the viewport edge fade: {:?}",
        geometry.cards
    );
    let top = 800. / 2. - 800. * tuning().viewport_fraction / 2.;
    let bottom = top + 800. * tuning().viewport_fraction;
    for (_, rect, alpha) in &geometry.cards {
        assert!(*alpha > 0., "only visible copies are kept");
        assert!(
            rect.loc.y < bottom && rect.loc.y + rect.size.h > top,
            "every kept card intersects the viewport: {rect:?}"
        );
    }
}

#[test]
fn scrolling_wraps_after_one_full_period() {
    let windows: Vec<_> = (0..10).map(|id| (id as u64, size(1100., 700.))).collect();
    let start = rail_geometry(area(800.), 1., &windows, 0., &tuning());
    // Heights are uniform, so the period is ten card bands. Each band
    // includes the vertical room the sheared mesh adds outside its slot.
    let base = (800. * tuning().height_fraction).clamp(tuning().base_min, tuning().base_max);
    let card_height = 700. * base / 800.;
    let card_width = 1100. * base / 800.;
    let extra = card_width * tuning().resting_angle.sin().abs() * tuning().shear;
    let period = (card_height + extra) * 10. + tuning().gap * 10.;
    let wrapped = rail_geometry(area(800.), 1., &windows, period, &tuning());
    let before: Vec<_> = start
        .cards
        .iter()
        .map(|(id, rect, _)| (*id, rect.loc.y))
        .collect();
    let after: Vec<_> = wrapped
        .cards
        .iter()
        .map(|(id, rect, _)| (*id, rect.loc.y))
        .collect();
    assert_eq!(
        before.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        after.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        "a full period returns the same cards"
    );
    for ((_, left), (_, right)) in before.iter().zip(after.iter()) {
        assert!(
            (left - right).abs() < 0.01,
            "a full period returns the same positions: {left} vs {right}"
        );
    }
}

#[test]
fn an_overflowing_strip_starts_with_the_mru_card_at_the_top() {
    let windows: Vec<_> = (0..10).map(|id| (id as u64, size(1000., 700.))).collect();
    let geometry = rail_geometry(area(800.), 1., &windows, 0., &tuning());
    let top = 800. / 2. - 800. * tuning().viewport_fraction / 2.;
    let first = geometry
        .cards
        .iter()
        .find(|(id, _, _)| *id == 0)
        .expect("the MRU card is visible");
    let first_top = visual_bounds(first.1, &tuning()).0;
    assert!(
        (first_top - top).abs() < 0.01,
        "the MRU card opens the strip: {first_top} vs {top}"
    );
    assert!(
        geometry
            .cards
            .iter()
            .all(|(_, rect, _)| visual_bounds(*rect, &tuning()).0 >= top - 0.5),
        "nothing is drawn above the viewport"
    );
}

#[test]
fn an_empty_workspace_placeholder_is_transparent_rounded_and_marked() {
    let width = 160;
    let height = 100;
    let pixels = super::render::card_overlay_pixels(width, height, 12., 2., true, false);
    let alpha_at = |x: usize, y: usize| pixels[(y * width + x) * 4 + 3];
    assert_eq!(alpha_at(0, 0), 0, "the rounded corner stays transparent");
    assert_eq!(
        alpha_at(width - 1, 0),
        0,
        "the other corner stays transparent"
    );
    let center = (height / 2 * width + width / 2) * 4;
    assert!(
        pixels[center + 3] > 180,
        "the plus is visible in the center"
    );
    assert!(pixels[center] > 180 && pixels[center + 1] > 180 && pixels[center + 2] > 180);
    assert!(alpha_at(width / 2, height / 2 - 30) > 20);
}

#[test]
fn rail_only_owns_input_over_its_cards() {
    let mut clock = Clock::default();
    let mut ui = StageManagerUi::new(clock.clone());
    ui.update_config(false);
    let output = Output::new(
        "test".to_owned(),
        smithay::output::PhysicalProperties {
            size: (0, 0).into(),
            subpixel: smithay::output::Subpixel::Unknown,
            make: "test".into(),
            model: "test".into(),
            serial_number: String::new(),
        },
    );
    let rect = Rectangle::new(Point::from((100., 100.)), size(160., 100.));
    {
        let mut outputs = ui.outputs.borrow_mut();
        let state = outputs
            .entry(output.clone())
            .or_insert_with(OutputState::new);
        state.reveal = 1.;
        state.cards.push(StageRailCard {
            core_id: 1,
            workspace: Some(7),
            members: Vec::new(),
            front: None,
            privacy: CardPrivacy::Normal,
            slot_size: rect.size,
            geometry: rect,
            angle: 0.,
            alpha: 1.,
            drop_target: false,
            interactive: true,
            plate: false,
        });
    }

    let center = rect.loc + Point::from((rect.size.w / 2., rect.size.h / 2.));
    assert!(ui.covers(&output, center), "the thumbnail owns its rect");
    assert!(
        !ui.covers(&output, Point::from((center.x, 20.))),
        "above the centred card the left strip is click-through"
    );
    assert!(
        !ui.covers(&output, Point::from((300., center.y))),
        "right of the card is click-through"
    );
    assert!(
        !ui.covers(&output, Point::from((center.x, 260.))),
        "below the card is click-through"
    );
}

#[test]
fn a_drop_target_placeholder_has_an_accent_border() {
    let width = 160;
    let height = 100;
    let plain = super::render::card_overlay_pixels(width, height, 12., 2., true, false);
    let target = super::render::card_overlay_pixels(width, height, 12., 2., true, true);
    assert_ne!(plain, target);
    assert!(target
        .chunks_exact(4)
        .zip(plain.chunks_exact(4))
        .any(|(target, plain)| target[3] > plain[3].saturating_add(20)));
}

#[test]
fn a_hover_leaving_mid_flip_keeps_the_velocity() {
    let mut clock = Clock::default();
    let mut ui = StageManagerUi::new(clock.clone());
    ui.update_config(false);
    let output = Output::new(
        "test".to_owned(),
        smithay::output::PhysicalProperties {
            size: (0, 0).into(),
            subpixel: smithay::output::Subpixel::Unknown,
            make: "test".into(),
            model: "test".into(),
            serial_number: String::new(),
        },
    );
    let rect = Rectangle::new(Point::from((100., 100.)), size(160., 100.));
    {
        let mut outputs = ui.outputs.borrow_mut();
        let state = outputs
            .entry(output.clone())
            .or_insert_with(OutputState::new);
        state.cards.push(StageRailCard {
            core_id: 1,
            workspace: Some(7),
            members: Vec::new(),
            front: None,
            privacy: CardPrivacy::Normal,
            slot_size: rect.size,
            geometry: rect,
            angle: 0.,
            alpha: 1.,
            drop_target: false,
            interactive: true,
            plate: false,
        });
    }

    let center = rect.loc + Point::from((rect.size.w / 2., rect.size.h / 2.));
    assert!(ui.pointer_moved(&output, center, area(800.)));
    let start = clock.now_unadjusted();
    clock.set_unadjusted(start + Duration::from_millis(60));
    let before = ui
        .outputs
        .borrow()
        .get(&output)
        .unwrap()
        .hover_flips
        .get(&1)
        .unwrap()
        .velocity();
    assert!(before > 0., "the flip is still rising: {before}");

    // Leaving the card mid-flip retargets to zero from the current value.
    assert!(ui.pointer_moved(&output, Point::from((600., 600.)), area(800.)));
    let after = ui
        .outputs
        .borrow()
        .get(&output)
        .unwrap()
        .hover_flips
        .get(&1)
        .unwrap()
        .velocity();
    assert!(
        (after - before).abs() < 1e-6,
        "the reversal keeps the current velocity: {after} vs {before}"
    );
}

#[test]
fn the_reveal_cascades_the_cards_out() {
    let windows: Vec<_> = (0..6).map(|id| (id as u64, size(1000., 700.))).collect();
    let partial = rail_geometry(area(800.), 0.75, &windows, 0., &tuning());
    let first = partial.cards.iter().find(|(id, _, _)| *id == 0).unwrap();
    let last = partial.cards.iter().find(|(id, _, _)| *id == 5).unwrap();
    assert!(
        first.2 > last.2,
        "the top card leads the reveal: {} vs {}",
        first.2,
        last.2
    );
    assert!(last.2 < 0.5, "the last card is still fading in: {}", last.2);
    assert!(
        first.1.loc.x > last.1.loc.x,
        "the top card is further out than the last: {} vs {}",
        first.1.loc.x,
        last.1.loc.x
    );
    let full = rail_geometry(area(800.), 1., &windows, 0., &tuning());
    assert_eq!(full.cards.len(), 6);
    assert!(full.cards.iter().all(|(_, _, alpha)| *alpha > 0.99));
}

#[test]
fn the_ring_keeps_the_same_gap_across_the_seam() {
    let windows: Vec<_> = (0..10).map(|id| (id as u64, size(1000., 700.))).collect();
    // Scroll up so the wrapped tail is entering just above the first card.
    let geometry = rail_geometry(area(800.), 1., &windows, -40., &tuning());
    let first = geometry.cards.iter().find(|(id, _, _)| *id == 0).unwrap();
    let last = geometry.cards.iter().find(|(id, _, _)| *id == 9).unwrap();
    let seam = visual_bounds(first.1, &tuning()).0 - visual_bounds(last.1, &tuning()).1;
    assert!(
        (seam - tuning().gap).abs() < 0.01,
        "head and tail keep the projected card gap: {seam}"
    );
}

#[test]
fn sheared_cards_keep_a_visual_gap_instead_of_merging() {
    let windows: Vec<_> = (0..12).map(|id| (id as u64, size(1600., 900.))).collect();
    let geometry = rail_geometry(area(900.), 1., &windows, -120., &tuning());
    let mut bounds: Vec<(f64, f64)> = geometry
        .cards
        .iter()
        .map(|(_, rect, _)| visual_bounds(*rect, &tuning()))
        .collect();
    bounds.sort_by(|a, b| a.0.total_cmp(&b.0));
    for pair in bounds.windows(2) {
        let gap = pair[1].0 - pair[0].1;
        assert!(
            gap >= tuning().gap - 0.01,
            "projected cards keep their visual gap: {gap}"
        );
    }
}

#[test]
fn a_short_strip_stays_centred_and_opaque() {
    let windows = vec![(1, size(1000., 700.)), (2, size(1000., 700.))];
    let geometry = rail_geometry(area(800.), 1., &windows, 0., &tuning());
    assert!(!geometry.scrolling);
    assert_eq!(geometry.cards.len(), 2);
    assert_eq!(geometry.cards[0].0, 1, "MRU stays on top");
    assert!(
        geometry.cards[0].1.loc.y < geometry.cards[1].1.loc.y,
        "the short strip keeps its order"
    );
    let card = geometry.cards[0].1;
    assert!(card.loc.y > 0., "cards sit inside the working area");
    assert!(geometry.cards.iter().all(|(_, _, alpha)| *alpha == 1.));
    let top = visual_bounds(geometry.cards.first().unwrap().1, &tuning()).0;
    let bottom = visual_bounds(geometry.cards.last().unwrap().1, &tuning()).1;
    assert!(
        (top + bottom - 800.).abs() < 0.01,
        "the projected short strip is vertically centred: {top}..{bottom}"
    );
}

#[test]
fn a_custom_tuning_changes_the_rail_without_touching_the_state_machine() {
    let windows = vec![(1, size(1000., 800.)), (2, size(1000., 800.))];
    let default = rail_geometry(area(800.), 1., &windows, 0., &tuning());
    let custom = StageRailTuning {
        gap: 40.,
        height_fraction: 0.2,
        ..tuning()
    };
    let tuned = rail_geometry(area(800.), 1., &windows, 0., &custom);

    let default_card = default.cards[0].1;
    let tuned_card = tuned.cards[0].1;
    assert!((default_card.size.h - 80.).abs() < 0.01);
    assert!((tuned_card.size.h - 160.).abs() < 0.01);

    let gap = |geometry: &RailGeometry, tuning: &StageRailTuning| {
        visual_bounds(geometry.cards[1].1, tuning).0 - visual_bounds(geometry.cards[0].1, tuning).1
    };
    assert!((gap(&default, &tuning()) - tuning().gap).abs() < 0.01);
    assert!((gap(&tuned, &custom) - 40.).abs() < 0.01);
}

#[test]
fn card_content_rect_letterboxes_the_window_inside_the_card() {
    let card = Rectangle::new(Point::from((10., 20.)), size(160., 100.));

    // Wider than the card: the width fills, the height is centred.
    let wide = card_content_rect(card, size(1920., 1080.));
    assert!((wide.size.w - 160.).abs() < 0.01, "{wide:?}");
    assert!((wide.size.h - 90.).abs() < 0.01, "{wide:?}");
    assert!((wide.loc.x - 10.).abs() < 0.01, "{wide:?}");
    assert!((wide.loc.y - 25.).abs() < 0.01, "{wide:?}");

    // Taller than the card: the height fills, the width is centred.
    let tall = card_content_rect(card, size(1080., 1920.));
    assert!((tall.size.h - 100.).abs() < 0.01, "{tall:?}");
    assert!((tall.size.w - 56.25).abs() < 0.01, "{tall:?}");
    assert!(
        (tall.loc.x - (10. + (160. - 56.25) / 2.)).abs() < 0.01,
        "{tall:?}"
    );

    // Degenerate sizes keep the card outline so callers never divide by zero.
    assert_eq!(card_content_rect(card, size(0., 0.)), card);
}

#[test]
fn the_stack_plates_are_half_transparent_unless_they_back_the_front_card() {
    let center_alpha = |bytes: &[u8]| bytes[(20 * 64 + 32) * 4 + 3];
    let solid = super::render::stack_plate_pixels(64, 40, 8., 1., true);
    let glass = super::render::stack_plate_pixels(64, 40, 8., 1., false);
    assert_eq!(
        center_alpha(&solid),
        255,
        "the plate behind the front window must stay opaque"
    );
    let alpha = center_alpha(&glass);
    assert!(
        (i32::from(alpha) - 128).abs() <= 2,
        "the stack plates are half transparent: {alpha}"
    );
}

#[test]
fn the_stack_layout_trails_the_plates_inside_the_card() {
    let slot = size(160., 100.);
    // A 16:9 front window fills the slot's width; the plates trail below.
    let layout = stack_layout(slot, size(1920., 1080.), 3).expect("the slot is valid");
    assert_eq!(layout.count, 3);
    assert!((layout.card.w - 160.).abs() < 0.01, "{layout:?}");
    assert!((layout.card.h - 90.).abs() < 0.01, "{layout:?}");
    let front = layout.card_rect(0);
    assert!((front.loc.x - 0.).abs() < 0.01, "{front:?}");
    assert!((front.loc.y - 0.).abs() < 0.01, "{front:?}");
    let second = layout.card_rect(1);
    assert!((second.loc.y - front.loc.y - layout.step.y).abs() < 0.01);
    // Every plate stays inside the slot, so the flight can land on it.
    for index in 0..layout.count {
        let rect = layout.card_rect(index);
        assert!(rect.loc.x >= -0.01, "{rect:?}");
        assert!(rect.loc.y >= -0.01, "{rect:?}");
        assert!(rect.loc.x + rect.size.w <= slot.w + 0.01, "{rect:?}");
        assert!(rect.loc.y + rect.size.h <= slot.h + 0.01, "{rect:?}");
    }

    // A single window has no stack to trail.
    let single = stack_layout(slot, size(1920., 1080.), 1).expect("the slot is valid");
    assert_eq!(single.count, 1);
    assert!(single.step.x.abs() < 0.01 && single.step.y.abs() < 0.01);

    // More windows than cards still cap at the stack depth.
    assert_eq!(
        stack_layout(slot, size(1920., 1080.), 9)
            .expect("the slot is valid")
            .count,
        STACK_CARDS
    );

    // A degenerate slot is rejected instead of producing a zero card.
    assert!(stack_layout(size(0., 0.), size(1920., 1080.), 2).is_none());
}

#[test]
fn a_flight_ends_on_the_cards_projected_content() {
    let slot = Rectangle::new(Point::from((100., 200.)), size(300., 200.));
    let content = Rectangle::new(Point::from((130., 215.)), size(240., 160.));
    let angle = -0.62;
    let shear = 0.2;
    let projected = projected_content_rect(slot, content, angle, shear);
    assert!((projected.loc.x - (100. + 30. * angle.cos())).abs() < 1e-9);
    assert!((projected.loc.y - (200. + 15. + 30. * angle.sin() * shear)).abs() < 1e-9);
    assert_eq!(projected.size, content.size);

    // Without an angle or shear the content sits where it was laid out.
    let flat = projected_content_rect(slot, content, 0., 0.);
    assert!((flat.loc.x - content.loc.x).abs() < 1e-9);
    assert!((flat.loc.y - content.loc.y).abs() < 1e-9);
}

#[test]
fn a_return_flight_grows_back_without_the_collect_overshoot() {
    let flight = WorkspaceFlight {
        core_id: 1,
        from: Rectangle::new(Point::from((20., 240.)), size(20., 16.)),
        to: Rectangle::new(Point::from((100., 100.)), size(200., 100.)),
        from_angle: -0.6,
        to_angle: 0.,
        incoming: false,
        workspace: None,
        returning: true,
        members: Vec::new(),
    };

    let (start, start_angle) = return_pose(&flight, 0.);
    assert_eq!(start, flight.from, "the return starts at the current pose");
    assert!((start_angle - flight.from_angle).abs() < 1e-9);

    let (end, end_angle) = return_pose(&flight, 1.);
    assert_eq!(end, flight.to, "the return ends on the window");
    assert!(end_angle.abs() < 1e-9);

    let mut last = 0.;
    for step in 0..=20 {
        let (pose, _) = return_pose(&flight, step as f64 / 20.);
        assert!(
            pose.size.w >= last - 1e-9,
            "the window only grows: {} then {}",
            last,
            pose.size.w
        );
        last = pose.size.w;
    }
    assert!(
        last <= flight.to.size.w + 1e-6,
        "a return never overshoots the window"
    );
}

#[test]
fn an_outgoing_flight_hands_off_only_when_it_reaches_the_card() {
    let flight = WorkspaceFlight {
        core_id: 1,
        from: Rectangle::new(Point::from((100., 100.)), size(1000., 600.)),
        to: Rectangle::new(Point::from((20., 240.)), size(20., 16.)),
        from_angle: 0.,
        to_angle: -0.6,
        incoming: false,
        workspace: Some(1),
        returning: false,
        members: Vec::new(),
    };

    // Early in the flight the pose is still far from the card.
    assert!(!flight_landed(&flight, 0.9, 0.9));
    // The pose-exact check accepts the final frame even if the curve lags.
    assert!(flight_landed(&flight, 1., 0.9));
    // The linear guard snaps the last few frames so the card never shows first.
    assert!(flight_landed(&flight, 0.98, WORKSPACE_LANDING_HANDOFF));

    // An incoming flight lands on the stage, never on a rail card.
    let incoming = WorkspaceFlight {
        incoming: true,
        ..flight
    };
    assert!(!flight_landed(&incoming, 1., 1.));
}

#[test]
fn rail_reveal_is_limited_to_the_working_area() {
    // Top bar (40px) and Dock (40px) reserve the outer bands.
    let area = Rectangle::new(Point::from((0., 40.)), Size::from((1280., 760.)));
    assert!(!rail_should_reveal(
        Point::from((1., 20.)),
        area,
        6.,
        200.,
        40.,
        false
    ));
    assert!(rail_should_reveal(
        Point::from((1., 100.)),
        area,
        6.,
        200.,
        40.,
        false
    ));
    assert!(!rail_should_reveal(
        Point::from((1., 820.)),
        area,
        6.,
        200.,
        40.,
        true
    ));
    assert!(rail_should_reveal(
        Point::from((150., 100.)),
        area,
        6.,
        200.,
        40.,
        true
    ));
    assert!(!rail_should_reveal(
        Point::from((300., 100.)),
        area,
        6.,
        200.,
        40.,
        true
    ));
}
