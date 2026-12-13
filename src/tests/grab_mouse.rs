use smithay::utils::Point;

use super::*;

#[test]
fn grab_mouse_when_focused_clamps_the_cursor_inside_the_window() {
    let config =
        clarion_config::Config::parse_mem("window-rule { grab-mouse-when-focused true; }")
            .unwrap();
    let mut f = Fixture::with_config(config);
    f.add_output(1, (1280, 800));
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

    f.clarion().layout.toggle_window_floating(None);
    f.clarion().layout.move_floating_window(
        None,
        clarion_ipc::PositionChange::SetFixed(200.),
        clarion_ipc::PositionChange::SetFixed(200.),
        false,
    );
    f.clarion_complete_animations();

    f.clarion_state().move_cursor(Point::from((1000., 700.)));

    let loc = f
        .clarion()
        .seat
        .get_pointer()
        .unwrap()
        .current_location();
    let output = f.clarion_output(1);
    let rect = f
        .clarion()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .active_window_visual_rectangle()
        .unwrap();
    let geo = f
        .clarion()
        .global_space
        .output_geometry(&output)
        .unwrap()
        .loc
        .to_f64();

    assert!(
        loc.x >= geo.x + rect.loc.x && loc.x <= geo.x + rect.loc.x + rect.size.w,
        "cursor x {loc:?} must stay inside the window rect {rect:?}"
    );
    assert!(
        loc.y >= geo.y + rect.loc.y && loc.y <= geo.y + rect.loc.y + rect.size.h,
        "cursor y {loc:?} must stay inside the window rect {rect:?}"
    );
    assert!(loc.x < 900., "the cursor must not reach the far corner");
}
