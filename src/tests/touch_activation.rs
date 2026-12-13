use smithay::backend::input::InputTime;
use smithay::utils::SERIAL_COUNTER;

use super::Fixture;

#[test]
fn touch_down_serial_validates_an_activation_token() {
    let mut f = Fixture::new();
    f.add_output(1, (640, 400));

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

    let server_surface = f
        .clarion()
        .layout
        .windows()
        .next()
        .unwrap()
        .1
        .toplevel()
        .wl_surface()
        .clone();
    let touch = f.clarion().seat.add_touch();
    let older = SERIAL_COUNTER.next_serial();
    let serial = SERIAL_COUNTER.next_serial();
    touch.down(
        f.clarion_state(),
        Some((server_surface, smithay::utils::Point::from((0., 0.)))),
        &smithay::input::touch::DownEvent {
            slot: None.into(),
            location: (10., 10.).into(),
            serial,
            time: InputTime::from_millis(1),
        },
    );

    let seat = f.clarion().seat.clone();
    assert!(
        crate::handlers::touch_activation_is_recent(&seat, serial),
        "the touch down serial should validate its activation token"
    );
    assert!(
        !crate::handlers::touch_activation_is_recent(&seat, older),
        "an older serial must not be validated by a later touch down"
    );
}
