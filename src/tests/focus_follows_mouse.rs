use clarion_config::input::FocusFollowsMouse;
use clarion_config::Config;
use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::Point;

use super::client::ClientId;
use super::Fixture;
use crate::layout::HitType;

fn create_window(f: &mut Fixture, client: ClientId) -> Window {
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    window.attach_new_buffer();
    window.set_size(100, 100);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
    f.clarion().layout.active_window().unwrap().window.clone()
}

/// Output 1 holds `w1`; output 2 holds `w2` and `w3`, with `w2` focused. Afterwards
/// output 1 and `w1` are focused again.
fn setup(outputs_only: bool) -> (Fixture, Window, Window, Window, Output, Output) {
    let mut config = Config::default();
    config.layout.auto_stack_new_windows = false;
    config.input.focus_follows_mouse = Some(FocusFollowsMouse {
        outputs_only: Some(outputs_only),
        max_scroll_amount: None,
    });

    let mut f = Fixture::with_config(config);
    f.add_output(1, (1280, 800));
    f.add_output(2, (1280, 800));
    let output1 = f.clarion_output(1);
    let output2 = f.clarion_output(2);
    let client = f.add_client();

    f.clarion().layout.focus_output(&output1);
    f.clarion_complete_animations();
    let w1 = create_window(&mut f, client);

    f.clarion().layout.focus_output(&output2);
    f.clarion_complete_animations();
    let w2 = create_window(&mut f, client);
    let w3 = create_window(&mut f, client);
    f.clarion().layout.activate_window(&w2);

    f.clarion().layout.focus_output(&output1);
    f.clarion_complete_animations();
    assert_eq!(f.clarion().layout.active_output(), Some(&output1));
    assert_eq!(f.clarion().layout.active_window().unwrap().window, w1);

    (f, w1, w2, w3, output1, output2)
}

fn hover_output_2_window_3(f: &mut Fixture, w3: &Window, output2: &Output, output1: &Output) {
    let previous = Point::from((10., 10.));
    let current = f.clarion().contents_under(previous);
    assert_eq!(current.output.as_ref(), Some(output1));

    let new_focus = crate::compositor::PointContents {
        output: Some(output2.clone()),
        surface: None,
        window: Some((
            w3.clone(),
            HitType::Activate {
                is_tab_indicator: false,
            },
        )),
        layer: None,
        hot_corner: None,
    };

    f.clarion().handle_focus_follows_mouse(&new_focus, Some(previous));
    f.clarion_complete_animations();
}

#[test]
fn outputs_only_focus_follows_mouse_switches_output_but_not_the_hovered_window() {
    let (mut f, _w1, w2, w3, output1, output2) = setup(true);
    hover_output_2_window_3(&mut f, &w3, &output2, &output1);

    assert_eq!(f.clarion().layout.active_output(), Some(&output2));
    // Output 2's own focused window took over; the window under the pointer did not.
    assert_eq!(f.clarion().layout.active_window().unwrap().window, w2);
}

#[test]
fn focus_follows_mouse_focuses_the_window_under_the_pointer() {
    let (mut f, _w1, _w2, w3, output1, output2) = setup(false);
    hover_output_2_window_3(&mut f, &w3, &output2, &output1);

    assert_eq!(f.clarion().layout.active_output(), Some(&output2));
    assert_eq!(f.clarion().layout.active_window().unwrap().window, w3);
}
