use clarion_config::Config;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource as _;

use super::Fixture;

fn create_window(f: &mut Fixture, client: super::client::ClientId) -> WlSurface {
    let window = f.client(client).create_window();
    let surface = window.surface.clone();
    window.commit();
    f.double_roundtrip(client);
    let window = f.client(client).window(&surface);
    window.attach_new_buffer();
    window.set_size(100, 100);
    window.ack_last_and_commit();
    f.double_roundtrip(client);
    f.clarion()
        .layout
        .active_window()
        .unwrap()
        .window
        .toplevel()
        .unwrap()
        .wl_surface()
        .clone()
}

#[test]
fn lock_screen_layer_filter_only_keeps_the_input_method_client() {
    let mut f = Fixture::with_config(Config::default());
    f.add_output(1, (1280, 800));
    let client_a = f.add_client();
    let surface_a = create_window(&mut f, client_a);
    let client_b = f.add_client();
    let surface_b = create_window(&mut f, client_b);

    let a = surface_a.client().unwrap();
    let b = surface_b.client().unwrap();
    assert_ne!(a, b);

    // Unlocked (or no input method): every layer may be shown.
    assert!(crate::scene::layer_visible_while_locked(None, Some(&a)));
    // Locked with an input method: only that client's layers are shown.
    assert!(crate::scene::layer_visible_while_locked(
        Some(&a),
        Some(&a)
    ));
    assert!(!crate::scene::layer_visible_while_locked(
        Some(&a),
        Some(&b)
    ));
    assert!(!crate::scene::layer_visible_while_locked(Some(&a), None));
}
