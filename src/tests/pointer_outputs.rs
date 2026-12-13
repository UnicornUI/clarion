use super::Fixture;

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
