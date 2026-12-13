use super::*;

fn place_pointer(f: &mut Fixture, output: &smithay::output::Output, local: (f64, f64)) {
    let geometry = f
        .clarion()
        .global_space
        .output_geometry(output)
        .unwrap()
        .loc
        .to_f64();
    f.clarion()
        .seat
        .get_pointer()
        .unwrap()
        .set_location(geometry + smithay::utils::Point::from(local));
    f.clarion().refresh_pointer_outputs();
}

#[test]
fn pointer_outputs_follow_the_cursor_between_outputs() {
    let mut f = Fixture::new();
    f.add_output(1, (640, 400));
    f.add_output(2, (640, 400));
    let first = f.clarion_output(1);
    let second = f.clarion_output(2);

    place_pointer(&mut f, &first, (10., 10.));
    assert_eq!(
        f.clarion()
            .outputs_overlapping_pointer
            .iter()
            .map(|output| output.name())
            .collect::<Vec<_>>(),
        [first.name()]
    );

    place_pointer(&mut f, &second, (10., 10.));
    assert_eq!(
        f.clarion()
            .outputs_overlapping_pointer
            .iter()
            .map(|output| output.name())
            .collect::<Vec<_>>(),
        [second.name()]
    );
}

#[test]
fn moving_the_cursor_to_its_own_output_keeps_its_position() {
    let mut f = Fixture::new();
    f.add_output(1, (640, 400));
    f.add_output(2, (640, 400));
    let first = f.clarion_output(1);
    let second = f.clarion_output(2);

    place_pointer(&mut f, &second, (30., 40.));
    let before = f
        .clarion()
        .seat
        .get_pointer()
        .unwrap()
        .current_location();

    // Focusing the output the pointer already sits on must not recentre it; this is what
    // makes scrolling a bar on a non-focused output stop jumping the cursor.
    f.clarion_state().move_cursor_to_output(&second);

    let after = f.clarion().seat.get_pointer().unwrap().current_location();
    assert_eq!(after, before, "cursor should not warp within its own output");

    // Moving it to the other output still recentres there.
    f.clarion_state().move_cursor_to_output(&first);
    let moved = f.clarion().seat.get_pointer().unwrap().current_location();
    assert_ne!(moved, before, "cursor should still move to another output");
}

#[test]
fn focusing_another_monitor_queues_a_redraw() {
    let mut f = Fixture::new();
    f.add_output(1, (640, 400));
    f.add_output(2, (640, 400));
    f.clarion_focus_output(1);

    // The fixture queues one startup frame per output; consuming them leaves the
    // schedules waiting rather than queued, so a later queue is observable.
    for state in f.clarion().output_state.values_mut() {
        state
            .schedule
            .finish_redraw(std::time::Duration::ZERO, &crate::backend::RenderResult::Skipped);
    }
    assert!(
        !f.clarion()
            .output_state
            .values()
            .any(|state| state.schedule.is_queued()),
        "redraw queue should be idle before the action"
    );

    // Put the pointer on the target output first: the action won't warp, so the
    // queue can only come from the focus change itself.
    let second = f.clarion_output(2);
    place_pointer(&mut f, &second, (10., 10.));
    for state in f.clarion().output_state.values_mut() {
        state
            .schedule
            .finish_redraw(std::time::Duration::ZERO, &crate::backend::RenderResult::Skipped);
    }

    f.clarion_state()
        .do_action(clarion_config::Action::FocusMonitor("headless-2".into()), false);

    assert!(
        f.clarion()
            .output_state
            .values()
            .all(|state| state.schedule.is_queued()),
        "a monitor focus change must queue a redraw on every output"
    );
}

#[test]
fn moving_a_window_to_the_monitor_under_the_cursor_queues_a_redraw() {
    let mut f = Fixture::new();
    f.add_output(1, (640, 400));
    f.add_output(2, (640, 400));
    f.clarion_focus_output(1);

    let id = f.add_client();
    let window = f.client(id).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(id);
    let window = f.client(id).window(&surface);
    window.attach_new_buffer();
    window.set_size(100, 100);
    window.ack_last_and_commit();
    f.double_roundtrip(id);
    f.client(id).window(&surface).ack_last_and_commit();
    f.double_roundtrip(id);

    // Pointer on the target output: the move won't warp, so only the action can queue.
    let second = f.clarion_output(2);
    place_pointer(&mut f, &second, (10., 10.));
    for state in f.clarion().output_state.values_mut() {
        state
            .schedule
            .finish_redraw(std::time::Duration::ZERO, &crate::backend::RenderResult::Skipped);
    }

    f.clarion_state()
        .do_action(clarion_config::Action::MoveWindowToMonitor("headless-2".into()), false);

    assert!(
        f.clarion()
            .output_state
            .values()
            .all(|state| state.schedule.is_queued()),
        "moving a window to a monitor must queue a redraw on every output"
    );
}
